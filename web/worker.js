"use strict";

// Dedicated compute worker: 16 MP decoding must not block the UI thread.
// The WASM core loads once per worker; the main thread cancels in-flight work
// by terminating this worker and creating a fresh one for the next request.
import init, { analyze, render_png } from "./wasm/cloor.js";

const ready = init();
// Load failures are reported per request below; avoid an unhandled rejection.
ready.catch(() => {});

function errorMessage(error) {
  // Core errors cross the WASM boundary as plain strings.
  if (typeof error === "string") return error;
  return error?.message || String(error);
}

self.onmessage = async (event) => {
  const { id, kind } = event.data;
  try {
    await ready;
    if (kind === "analyze") {
      const data = analyze(new Uint8Array(event.data.bytes));
      self.postMessage({ id, ok: true, result: data });
    } else if (kind === "render") {
      const [r, g, b] = event.data.color;
      const png = render_png(event.data.width, event.data.height, r, g, b);
      self.postMessage({ id, ok: true, result: png }, [png.buffer]);
    } else {
      throw new Error("未知的计算请求。");
    }
  } catch (error) {
    self.postMessage({ id, ok: false, error: errorMessage(error) });
  }
};
