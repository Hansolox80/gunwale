// Reports Navigation Timing to the benchmark server once the load event has
// finished. Runs in the page itself, so the numbers are the engine's own.
(function () {
  function send() {
    var nav = performance.getEntriesByType("navigation")[0];
    if (!nav || !nav.loadEventEnd) return setTimeout(send, 20);
    var body = JSON.stringify({
      page: location.pathname,
      dcl: nav.domContentLoadedEventEnd,
      load: nav.loadEventEnd,
      resources: performance.getEntriesByType("resource").length,
    });
    fetch("/report", { method: "POST", body: body, keepalive: true });
  }
  window.addEventListener("load", function () { setTimeout(send, 0); });
})();
