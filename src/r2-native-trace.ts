// Temporary instrumentation for the isolated Windows diagnostic build.
const traceLines: string[] = [];
const dateEvents = new Set(["input", "change", "focusin", "focusout"]);

function showTrace() {
  const name = "r2-diagnostic-trace";
  let panel = document.getElementById(name);
  if (!panel) {
    panel = document.createElement("pre");
    panel.id = name;
    panel.setAttribute("aria-label", "隔离诊断记录");
    Object.assign(panel.style, {
      position: "fixed", inset: "0", overflow: "auto", zIndex: "2147483647", pointerEvents: "none",
      backgroundColor: "white", color: "black", whiteSpace: "pre-wrap", fontSize: "12px", margin: "0"
    });
    document.body.append(panel);
  }
  panel.textContent = traceLines.join("\n");
}

function addTrace(record: string, show = false) {
  traceLines.push(Math.round(performance.now()) + " " + record.slice(0, 1500));
  if (traceLines.length > 36) traceLines.shift();
  if (show || document.getElementById("r2-diagnostic-trace")) showTrace();
}

function describeFailure(value: unknown) {
  if (value instanceof Error) return (value.stack ?? value.message).split("\n").slice(0, 9).join(" | ");
  return typeof value === "string" ? value : typeof value;
}

if (location.hash === "#/main") {
  if (PerformanceObserver.supportedEntryTypes.includes("longtask")) {
    new PerformanceObserver(list => {
      for (const item of list.getEntries()) addTrace("LONGTASK duration-ms=" + Math.round(item.duration));
    }).observe({ entryTypes: ["longtask"] });
  }
  for (const name of dateEvents) {
    window.addEventListener(name, event => {
      const input = event.target;
      if (input instanceof HTMLInputElement && input.type === "date" && ["开始日期", "结束日期"].includes(input.getAttribute("aria-label") ?? "")) {
        addTrace(name + " " + input.getAttribute("aria-label") + " value=" + input.value + " bad-input=" + input.validity.badInput);
      }
    }, true);
  }
  window.addEventListener("error", event => addTrace("WINDOW ERROR " + describeFailure(event.error ?? event.message), true));
  window.addEventListener("unhandledrejection", event => addTrace("UNHANDLED " + describeFailure(event.reason), true));
  const emitError = console.error.bind(console);
  console.error = (...args: unknown[]) => {
    addTrace("CONSOLE ERROR " + args.map(describeFailure).join(" "), true);
    emitError(...args);
  };
  window.addEventListener("keydown", event => {
    if (event.key === "F9") {
      addTrace("F9 snapshot");
      showTrace();
    }
  }, true);
  addTrace("trace ready");
}
