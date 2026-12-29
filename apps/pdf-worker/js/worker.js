import init, { handle_request } from "/assets/pdf-worker/pdf_worker.js";

const ready = init({ module_or_path: "/assets/pdf-worker/pdf_worker_bg.wasm" });

self.onmessage = async ({ data }) => {
  try {
    await ready;
    const response = handle_request(data);
    const transfer = Array.isArray(response?.files)
      ? response.files
          .map(({ bytes }) => bytes?.buffer)
          .filter((buffer) => buffer instanceof ArrayBuffer)
      : [];
    self.postMessage(response, transfer);
  } catch (error) {
    self.postMessage({
      protocol_version: 1,
      request_id: typeof data?.request_id === "string" ? data.request_id : "unknown",
      operation: typeof data?.operation === "string" ? data.operation : "unknown",
      status: "error",
      code: "worker_exception",
      message: error instanceof Error ? error.message : String(error),
      duration_ms: 0,
    });
  }
};

self.onerror = ({ message, filename, lineno, colno }) => {
  console.error("Uncaught PDF worker error", { message, filename, lineno, colno });
};
