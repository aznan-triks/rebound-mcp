/* global window, TextDecoder */
(function () {
  'use strict';
  if (typeof window === 'undefined' || typeof window.fetch !== 'function') return;
  if (window.__reboundTelemetryMainInstalled) return;
  window.__reboundTelemetryMainInstalled = true;

  const ORIGIN = window.location && window.location.origin ? window.location.origin : '*';
  const MAX_CAPTURE_CHARS = 512 * 1024;
  const origFetch = window.fetch.bind(window);

  function postSample(rawText) {
    if (!rawText) return;
    if (!/(?:usageMetadata|usage_metadata|finishReason|modelVersion)/i.test(rawText)) return;
    try {
      window.postMessage({ __reboundTelemetryBridge: 1, rawText }, ORIGIN);
    } catch {
      // ignore postMessage errors
    }
  }

  async function drainTelemetryStream(resp) {
    try {
      if (!resp || !resp.clone || resp.bodyUsed) return;
      const cloned = resp.clone();
      if (cloned.body && typeof cloned.body.getReader === 'function') {
        const reader = cloned.body.getReader();
        const decoder = new TextDecoder('utf-8', { fatal: false });
        let buf = '';
        for (;;) {
          const { done, value } = await reader.read();
          if (value) {
            const chunk = decoder.decode(value, { stream: !done });
            buf += chunk;
            if (buf.length > MAX_CAPTURE_CHARS) {
              buf = buf.slice(-MAX_CAPTURE_CHARS);
            }
            if (/(?:usageMetadata|usage_metadata|finishReason)/i.test(chunk)) {
              postSample(buf.slice(-32768));
            }
          }
          if (done) break;
        }
        postSample(buf.slice(-65536));
        return;
      }
      const text = await cloned.text();
      postSample(text.slice(-65536));
    } catch {
      // never disrupt page fetch
    }
  }

  window.fetch = function (...args) {
    const reqUrl = typeof args[0] === 'string'
      ? args[0]
      : (args[0] && typeof args[0].url === 'string' ? args[0].url : '');
    const isInteresting = /GenerateContent|CountTokens|alkalimakersuite|generativelanguage/i.test(reqUrl);
    const promise = origFetch(...args);
    if (isInteresting) {
      promise.then(resp => {
        drainTelemetryStream(resp);
      }).catch(() => {});
    }
    return promise;
  };
})();
