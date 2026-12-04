import assert from 'node:assert/strict';
import { once } from 'node:events';

const [portText, action] = process.argv.slice(2);
const port = Number(portText);
assert.ok(Number.isInteger(port) && port >= 20000 && port <= 55000);
const commands = {
  'open-form': "document.querySelector('button.new-ticket')?.click(); true",
  'has-form': "Boolean(document.querySelector('.task-form-panel'))",
  'close-form': "document.querySelector('.task-form-panel button[aria-label=\"关闭\"]')?.click(); true",
  'open-written-task': "Array.from(document.querySelectorAll('.task-table tbody tr')).find(row => row.textContent.includes('F5 合成事项'))?.click(); true",
  'open-edit': "Array.from(document.querySelectorAll('.detail-panel button')).find(button => button.textContent.trim() === '编辑')?.click(); true",
  'set-title': "(() => { const input = document.querySelector('.task-form-panel input[placeholder=\"一句话说明要处理的事项\"]'); if (!input) return false; Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(input,'原生合成写事务 0422'); input.dispatchEvent(new InputEvent('input',{bubbles:true})); return input.value==='原生合成写事务 0422'; })()",
  'submit-edit': "(() => { const button = Array.from(document.querySelectorAll('.task-form-panel button')).find(item => item.textContent.trim()==='保存修改'); if (!button || button.disabled) return false; button.click(); return true; })()",
};
assert.ok(Object.hasOwn(commands, action));
const deadline = Date.now() + 8000;
let socket;
const events = new Map();
let sequence = 0;

function call(method, params) {
  return new Promise((resolve, reject) => {
    const id = ++sequence;
    const wait = setTimeout(() => reject(new Error('actual WebView command timed out')), 2500);
    events.set(id, message => {
      clearTimeout(wait);
      if (message.error) reject(new Error(message.error.message));
      else resolve(message.result);
    });
    socket.send(JSON.stringify({ id, method, params }));
  });
}
async function evaluate(expression) {
  const result = await call('Runtime.evaluate', { expression, returnByValue: true });
  assert.ok(!result.exceptionDetails, 'evaluation raised an error in the installed WebView');
  return result.result.value;
}

let targets = [];
while (Date.now() < deadline) {
  try {
    const response = await fetch('http://127.0.0.1:' + port + '/json/list', { signal: AbortSignal.timeout(1000) });
    targets = (await response.json()).filter(target => target.type === 'page' && target.title === 'In Line｜排着呢');
    if (targets.length > 0) break;
  } catch {}
  await new Promise(resolve => setTimeout(resolve, 150));
}
assert.ok(targets.length > 0, 'main application WebView debugging target not available');

try {
  for (const target of targets) {
    const endpoint = new URL(target.webSocketDebuggerUrl);
    assert.ok(['localhost','127.0.0.1'].includes(endpoint.hostname) && Number(endpoint.port) === port);
    socket = new WebSocket(endpoint);
    await Promise.race([once(socket,'open'), new Promise((_,reject) => setTimeout(() => reject(new Error('synthetic WebView socket open timeout')), 2500))]);
    socket.addEventListener('message', event => {
      const message = JSON.parse(event.data);
      const listener = events.get(message.id);
      if (listener) { events.delete(message.id); listener(message); }
    });
    if (await evaluate("Boolean(document.querySelector('button.new-ticket'))")) {
      const output = await evaluate(commands[action]);
      console.log(JSON.stringify({ scope: 'actual isolated installed WebView', action, output }));
      if (!output) process.exitCode = 2;
      break;
    }
    socket.close();
    socket = undefined;
  }
  assert.ok(socket, 'exact main renderer unavailable');
} finally {
  socket?.close();
}
