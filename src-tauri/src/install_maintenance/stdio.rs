use std::{collections::HashMap, future::Future, io};

use rmcp::{
    model::{ErrorCode, ErrorData, JsonRpcMessage, RequestId},
    service::{RoleServer, RxJsonRpcMessage, TxJsonRpcMessage},
    transport::{async_rw::AsyncRwTransport, Transport},
};
use tokio::io::{AsyncRead, AsyncWrite};

use super::{Admission, Operation, MESSAGE, PROCESS_ADMISSION};

/// Count a request through the completion of its serialized transport write.
/// The service handler can finish before its response is flushed to the peer.
struct TrackedStdio<T> {
    transport: T,
    admission: Admission,
    replies: HashMap<RequestId, Operation>,
}

pub fn sidecar_transport<R, W>(read: R, write: W) -> impl Transport<RoleServer, Error = io::Error>
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    TrackedStdio {
        transport: AsyncRwTransport::new_server(read, write),
        admission: PROCESS_ADMISSION.clone(),
        replies: HashMap::new(),
    }
}

impl<T: Transport<RoleServer, Error = io::Error>> Transport<RoleServer> for TrackedStdio<T> {
    type Error = io::Error;

    fn send(
        &mut self,
        item: TxJsonRpcMessage<RoleServer>,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        let id = match &item {
            JsonRpcMessage::Response(response) => Some(&response.id),
            JsonRpcMessage::Error(error) => error.id.as_ref(),
            _ => None,
        };
        let operation = id.and_then(|id| self.replies.remove(id));
        let write = self.transport.send(item);
        async move {
            let _operation = operation;
            write.await
        }
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleServer>> {
        loop {
            let item = self.transport.receive().await?;
            let JsonRpcMessage::Request(request) = &item else {
                return Some(item);
            };
            let message = if self.replies.contains_key(&request.id) {
                "Duplicate pending JSON-RPC request ID."
            } else if let Ok(operation) = self.admission.enter() {
                self.replies.insert(request.id.clone(), operation);
                return Some(item);
            } else {
                MESSAGE
            };
            // Write rejections directly so an invalid duplicate cannot release
            // the original outstanding request's permit.
            let error = ErrorData::new(ErrorCode::INTERNAL_ERROR, message, None);
            if self
                .transport
                .send(JsonRpcMessage::error(error, Some(request.id.clone())))
                .await
                .is_err()
            {
                return None;
            }
        }
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        self.transport.close().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    #[tokio::test]
    async fn drain_holds_the_stdio_request_until_its_response_is_written() {
        let admission = Admission::default();
        let (server, mut peer) = tokio::io::duplex(4096);
        let (read, write) = tokio::io::split(server);
        let mut transport = TrackedStdio {
            transport: AsyncRwTransport::new_server(read, write),
            admission: admission.clone(),
            replies: HashMap::new(),
        };

        peer.write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"ping\",\"id\":1}\n")
            .await
            .unwrap();
        let Some(JsonRpcMessage::Request(request)) = transport.receive().await else {
            panic!("valid request was not read");
        };
        let drain = admission.begin_drain().unwrap();
        let reply = JsonRpcMessage::error(
            ErrorData::new(ErrorCode::INTERNAL_ERROR, "test reply", None),
            Some(request.id),
        );
        let pending_write = transport.send(reply);
        assert!(!drain.wait_for_idle(Duration::ZERO).unwrap());
        pending_write.await.unwrap();
        assert!(drain.wait_for_idle(Duration::ZERO).unwrap());
        let mut line = String::new();
        BufReader::new(peer).read_line(&mut line).await.unwrap();
        assert!(line.contains("test reply"));
    }

    #[tokio::test]
    async fn new_stdio_requests_get_a_response_without_reaching_dispatch() {
        let admission = Admission::default();
        let _drain = admission.begin_drain().unwrap();
        let (server, mut peer) = tokio::io::duplex(4096);
        let (read, write) = tokio::io::split(server);
        let mut transport = TrackedStdio {
            transport: AsyncRwTransport::new_server(read, write),
            admission,
            replies: HashMap::new(),
        };

        peer.write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"ping\",\"id\":2}\n")
            .await
            .unwrap();
        peer.shutdown().await.unwrap();
        assert!(transport.receive().await.is_none());
        assert!(transport.replies.is_empty());
        let mut line = String::new();
        BufReader::new(peer).read_line(&mut line).await.unwrap();
        let response: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], 2);
        assert_eq!(response["error"]["message"], MESSAGE);
    }
}
