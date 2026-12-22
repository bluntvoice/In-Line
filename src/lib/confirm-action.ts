// The desktop dialog plugin replaces window.confirm with an asynchronous function.
// Use a real modal in this WebView. Only the affirmative button can grant consent.
let pending=false;

export async function confirmAction(message:string,action:string):Promise<boolean>{
  if(pending)return false;
  pending=true;
  let dialog:HTMLDialogElement|undefined;
  try{
    dialog=document.createElement("dialog");
    const modal=dialog;
    modal.className="action-confirm";
    modal.setAttribute("aria-label","确认操作");
    modal.setAttribute("aria-describedby","action-description");
    const description=document.createElement("p");
    description.id="action-description";
    description.textContent=message;
    const actions=document.createElement("div");
    const cancel=document.createElement("button");
    const accept=document.createElement("button");
    cancel.type=accept.type="button";
    cancel.className="button secondary";
    cancel.textContent="取消";
    cancel.autofocus=true;
    accept.className="button primary";
    accept.textContent=action;
    actions.append(cancel,accept);
    modal.append(description,actions);
    document.body.append(modal);
    return await new Promise<boolean>(resolve=>{
      const stop=()=>resolve(false);
      modal.oncancel=modal.onclose=cancel.onclick=stop;
      accept.onclick=event=>resolve(event.isTrusted && modal.open && modal.isConnected);
      modal.showModal();
      cancel.focus();
    });
  }catch{
    return false;
  }finally{
    pending=false;
    if(dialog?.open)dialog.close();
    dialog?.remove();
  }
}
