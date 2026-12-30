(function () {
  "use strict";

  // Inject the per-session CSRF token into every HTMX request (SPEC-09.R5).
  function csrfToken() {
    var body = document.body;
    return body ? body.getAttribute("data-csrf") || "" : "";
  }
  document.addEventListener("htmx:configRequest", function (event) {
    var token = csrfToken();
    if (token && event.detail && event.detail.headers) {
      event.detail.headers["X-CSRF-Token"] = token;
    }
  });

  // Reveal / hide secret values in the masked .env editor.
  function bindSecretReveals(root) {
    (root || document).querySelectorAll("[data-reveal-url]").forEach(function (button) {
      if (button.dataset.boundReveal === "1") {
        return;
      }
      button.dataset.boundReveal = "1";
      button.addEventListener("click", function () {
        var input = document.getElementById(button.dataset.target);
        if (!input) {
          return;
        }
        if (input.type === "text") {
          input.type = "password";
          input.value = "";
          button.textContent = "Reveal";
          return;
        }
        fetch(button.dataset.revealUrl, { credentials: "same-origin" })
          .then(function (resp) {
            if (!resp.ok) {
              throw new Error("reveal failed");
            }
            return resp.json();
          })
          .then(function (data) {
            input.type = "text";
            input.value = data.value || "";
            button.textContent = "Hide";
          })
          .catch(function () {
            button.textContent = "Reveal failed";
          });
      });
    });
  }

  // Reveal / hide masked database connection info on explicit click.
  function bindConnectionReveals(root) {
    (root || document)
      .querySelectorAll("[data-reveal-connection-url]")
      .forEach(function (button) {
        if (button.dataset.boundConnectionReveal === "1") {
          return;
        }
        var passEl = document.getElementById(button.dataset.passwordTarget);
        var urlEl = document.getElementById(button.dataset.urlTarget);
        if (!passEl || !urlEl) {
          return;
        }
        button.dataset.boundConnectionReveal = "1";
        var maskedPass = passEl.textContent;
        var maskedUrl = urlEl.textContent;
        button.addEventListener("click", function () {
          if (button.dataset.revealed === "1") {
            passEl.textContent = maskedPass;
            urlEl.textContent = maskedUrl;
            button.textContent = "Reveal";
            button.dataset.revealed = "0";
            return;
          }
          fetch(button.dataset.revealConnectionUrl, {
            credentials: "same-origin"
          })
            .then(function (resp) {
              if (!resp.ok) {
                throw new Error("reveal failed");
              }
              return resp.json();
            })
            .then(function (data) {
              passEl.textContent = data.password || "";
              urlEl.textContent = data.url || "";
              button.textContent = "Hide";
              button.dataset.revealed = "1";
            })
            .catch(function () {
              button.textContent = "Reveal failed";
            });
        });
      });
  }

  // SSE live logs (SPEC-08 /apps/:name/logs/stream).
  function bindLogs() {
    var panel = document.getElementById("log-panel");
    if (!panel || panel.dataset.logsBound === "1") {
      return;
    }
    var url = panel.getAttribute("data-logs-url");
    if (!url || !window.EventSource) {
      return;
    }
    panel.dataset.logsBound = "1";
    var output = document.getElementById("log-output");
    var status = document.getElementById("log-status");
    var source = new EventSource(url);
    source.onopen = function () {
      if (status) {
        status.textContent = "connected";
      }
    };
    source.onmessage = function (event) {
      if (output) {
        output.textContent += event.data + "\n";
        output.scrollTop = output.scrollHeight;
      }
    };
    source.onerror = function () {
      if (status) {
        status.textContent = "disconnected";
      }
    };
  }

  function init() {
    bindSecretReveals(document);
    bindConnectionReveals(document);
    bindLogs();
  }

  // Register Alpine CSP components (no unsafe-eval; SPEC-09.R7).
  document.addEventListener("alpine:init", function () {
    if (!window.Alpine || !window.Alpine.data) {
      return;
    }
    window.Alpine.data("secretReveal", function () {
      return {
        show: false,
        toggle: function () {
          this.show = !this.show;
        }
      };
    });
    window.Alpine.data("confirmModal", function () {
      return {
        open: false,
        confirmText: "",
        required: "",
        show: function (name) {
          this.required = name || "";
          this.confirmText = "";
          this.open = true;
        },
        cancel: function () {
          this.open = false;
          this.confirmText = "";
        },
        matches: function () {
          return this.confirmText.trim() === this.required;
        }
      };
    });
  });

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init);
  } else {
    init();
  }
  document.addEventListener("htmx:afterSwap", function () {
    bindSecretReveals(document);
    bindConnectionReveals(document);
    bindLogs();
  });
})();
