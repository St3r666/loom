// bridge.js - shared Loom RPC bridge for WebView2 and headless HTTP transports.
// The session token stays in memory only: it never enters the DOM, URLs, or
// error messages.
(function () {
  "use strict";

  var nextId = 1;
  var pending = new Map();
  var webview = window.chrome && window.chrome.webview ? window.chrome.webview : null;

  function settle(frame) {
    if (!frame || typeof frame !== "object") {
      return;
    }
    var entry = pending.get(frame.id);
    if (!entry) {
      return;
    }
    pending.delete(frame.id);
    if (frame.ok) {
      entry.resolve(frame.result);
    } else {
      entry.reject(new Error(typeof frame.error === "string" && frame.error.length > 0 ? frame.error : "rpc error"));
    }
  }

  if (webview) {
    webview.addEventListener("message", function (event) {
      var data = event.data;
      if (typeof data === "string") {
        try {
          data = JSON.parse(data);
        } catch (err) {
          return;
        }
      }
      settle(data);
    });
  }

  function rpc(method, params) {
    return new Promise(function (resolve, reject) {
      var id = nextId;
      nextId += 1;
      pending.set(id, { resolve: resolve, reject: reject });
      var frame = {
        token: window.__LOOM_TOKEN,
        id: id,
        method: method,
        params: params === undefined ? {} : params
      };
      var text = JSON.stringify(frame);

      if (webview) {
        webview.postMessage(text);
        return;
      }

      fetch("/rpc", {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "X-Loom-Token": window.__LOOM_TOKEN
        },
        body: text
      })
        .then(function (response) {
          return response.text().then(function (body) {
            return { status: response.status, body: body };
          });
        })
        .then(function (reply) {
          if (reply.status !== 200) {
            throw new Error("rpc failed");
          }
          var parsed;
          try {
            parsed = JSON.parse(reply.body);
          } catch (err) {
            throw new Error("rpc failed");
          }
          settle(parsed);
        })
        .catch(function (err) {
          if (!pending.has(id)) {
            return;
          }
          pending.delete(id);
          reject(new Error(err && err.message ? err.message : "rpc error"));
        });
    });
  }

  window.loom = {
    rpc: rpc
  };
})();
