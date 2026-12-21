// Dedicated local encrypted Password Manager page.
// Zero network access, live theme & locale updates, Private Mode guard.
(function () {
  "use strict";

  var MB = window.MB;
  var $ = function (id) { return document.getElementById(id); };

  var isPrivate = false;
  var entries = [];
  var revealedIds = {};
  var editingId = 0;
  var toastTimer = null;

  var searchInput = $("pw-search");
  var addBtn = $("pw-add-btn");
  var formEl = $("pw-form");
  var originInput = $("pw-origin");
  var userInput = $("pw-username");
  var passInput = $("pw-password");
  var passToggle = $("pw-password-toggle");
  var noteInput = $("pw-note");
  var listEl = $("pw-list");
  var importBtn = $("pw-import-csv");
  var importFile = $("pw-import-csv-file");
  var exportBtn = $("pw-export-csv");
  var clearAllBtn = $("pw-clear-all");
  var privateNotice = $("pw-private-notice");

  // Modal elements
  var modalBackdrop = $("modal-backdrop");
  var modalEl = $("modal");
  var modalTitle = $("modal-title");
  var modalDesc = $("modal-desc");
  var modalCheckRow = $("modal-check-row");
  var modalAck = $("modal-ack");
  var modalAckLabel = $("modal-ack-label");
  var modalTypeRow = $("modal-type-row");
  var modalTypeLabel = $("modal-type-label");
  var modalTypeInput = $("modal-type-input");
  var modalCancel = $("modal-cancel");
  var modalConfirm = $("modal-confirm");

  var activeModal = null;
  var lastFocused = null;

  function triggerEnterAnim(el, cls) {
    if (!el) return;
    el.classList.remove(cls);
    void el.offsetWidth;
    el.classList.add(cls);
  }

  function toast(text) {
    var el = $("toast");
    el.textContent = text;
    el.classList.add("show");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(function () { el.classList.remove("show"); }, 1800);
  }

  function renderNav() {
    var nav = $("page-nav");
    if (!nav) return;
    nav.textContent = "";
    var pages = (MB.meta && MB.meta.pages) || {};
    ["history", "bookmarks", "downloads", "passwords", "settings"].forEach(function (name) {
      var a = document.createElement("a");
      a.textContent = MB.t("pages." + name);
      if (pages[name]) a.href = pages[name];
      if (name === "passwords") {
        a.className = "active";
        a.setAttribute("aria-current", "page");
      }
      nav.appendChild(a);
    });
    var settingsLink = $("open-autofill-settings");
    if (settingsLink) {
      settingsLink.href = (pages.settings ? pages.settings + "#autofill" : "#");
    }
  }

  // ------------------------------------------------------------------
  // Double-Confirmation Modal
  // ------------------------------------------------------------------

  function updateModalState() {
    if (!activeModal) return;
    if (activeModal.mode === "checkbox") {
      modalConfirm.disabled = !modalAck.checked;
    } else if (activeModal.mode === "type") {
      modalConfirm.disabled = modalTypeInput.value.trim() !== activeModal.word;
    } else {
      modalConfirm.disabled = false;
    }
  }

  function closeModal() {
    modalBackdrop.hidden = true;
    activeModal = null;
    if (lastFocused && typeof lastFocused.focus === "function" && document.contains(lastFocused)) {
      lastFocused.focus();
    }
    lastFocused = null;
  }

  function openModal(opts) {
    lastFocused = document.activeElement;
    activeModal = opts;
    modalTitle.textContent = opts.title || "";
    modalDesc.textContent = opts.desc || "";
    modalConfirm.textContent = opts.confirmLabel || MB.t("modal.confirmAction");
    modalConfirm.className = opts.tone === "primary" ? "btn primary" : "btn danger confirm";

    if (opts.mode === "checkbox") {
      modalCheckRow.hidden = false;
      modalTypeRow.hidden = true;
      modalAck.checked = false;
      modalAckLabel.textContent = opts.ackLabel || "";
    } else {
      modalCheckRow.hidden = true;
      modalTypeRow.hidden = false;
      modalTypeLabel.textContent = MB.t("modal.typeToConfirm", { word: opts.word || "" });
      modalTypeInput.value = "";
      modalTypeInput.placeholder = opts.word || "";
    }

    updateModalState();
    modalBackdrop.hidden = false;
    triggerEnterAnim(modalBackdrop, "mb-fade-enter");
    triggerEnterAnim(modalEl, "mb-modal-enter");

    setTimeout(function () {
      if (opts.mode === "type") modalTypeInput.focus();
      else modalAck.focus();
    }, 0);
  }

  modalAck.addEventListener("change", updateModalState);
  modalTypeInput.addEventListener("input", updateModalState);
  modalTypeInput.addEventListener("keydown", function (e) {
    if (e.key === "Enter" && !modalConfirm.disabled) {
      e.preventDefault();
      modalConfirm.click();
    }
  });
  modalCancel.addEventListener("click", closeModal);
  modalBackdrop.addEventListener("click", function (e) {
    if (e.target === modalBackdrop) closeModal();
  });
  modalConfirm.addEventListener("click", function () {
    if (!activeModal || modalConfirm.disabled) return;
    var cb = activeModal.onConfirm;
    closeModal();
    if (typeof cb === "function") cb();
  });
  document.addEventListener("keydown", function (e) {
    if (e.key === "Escape" && !modalBackdrop.hidden) {
      e.preventDefault();
      e.stopPropagation();
      closeModal();
    }
  });

  // ------------------------------------------------------------------
  // Form & List Rendering
  // ------------------------------------------------------------------

  function openForm(entry) {
    if (isPrivate) return;
    editingId = entry ? entry.id : 0;
    originInput.value = entry ? (entry.origin || "") : "";
    userInput.value = entry ? (entry.username || "") : "";
    passInput.value = entry ? (entry.password || "") : "";
    passInput.type = "password";
    passToggle.textContent = MB.t("settings.autofill.reveal");
    noteInput.value = entry ? (entry.note || "") : "";
    originInput.classList.remove("invalid");
    formEl.hidden = false;
    originInput.focus();
  }

  function closeForm() {
    editingId = 0;
    formEl.hidden = true;
    passInput.value = "";
  }

  function renderPrivateState() {
    privateNotice.hidden = !isPrivate;
    addBtn.disabled = isPrivate;
    importBtn.disabled = isPrivate;
    exportBtn.disabled = isPrivate;
    clearAllBtn.disabled = isPrivate;
    if (isPrivate) closeForm();
  }

  function renderList() {
    listEl.textContent = "";
    var q = (searchInput.value || "").trim().toLowerCase();
    var filtered = entries.filter(function (item) {
      if (!q) return true;
      return (item.origin || "").toLowerCase().indexOf(q) !== -1 ||
        (item.username || "").toLowerCase().indexOf(q) !== -1 ||
        (item.note || "").toLowerCase().indexOf(q) !== -1;
    });

    if (!filtered.length) {
      var empty = document.createElement("div");
      empty.className = "empty-card";
      empty.textContent = MB.t(q ? "settings.autofill.emptyPasswords" : "passwords.empty");
      listEl.appendChild(empty);
      return;
    }

    filtered.forEach(function (item) {
      var row = document.createElement("div");
      row.className = "vault-row";

      var main = document.createElement("div");
      main.className = "vault-row-main";

      var icon = document.createElement("span");
      icon.className = "site-icon";
      icon.style.setProperty("--hue", String(MB.hueFor(MB.hostOf(item.origin) || item.origin || "")));
      var mono = document.createElement("span");
      mono.className = "mono";
      mono.textContent = MB.monogram(item.origin, item.origin);
      icon.appendChild(mono);

      var info = document.createElement("div");
      info.className = "vault-row-info";

      var title = document.createElement("div");
      title.className = "vault-row-title";
      title.textContent = MB.hostOf(item.origin) || item.origin || "";
      title.title = item.origin || "";

      var isShown = !!revealedIds[item.id];
      var secret = document.createElement("div");
      secret.className = "vault-secret" + (isShown ? " revealed" : "");
      secret.textContent = isShown ? (item.password || "") : "••••••••••••";

      info.appendChild(title);
      if (item.username) {
        var sub = document.createElement("div");
        sub.className = "vault-row-sub";
        sub.textContent = item.username;
        info.appendChild(sub);
      }
      info.appendChild(secret);
      if (item.note) {
        var note = document.createElement("div");
        note.className = "vault-row-note";
        note.textContent = item.note;
        info.appendChild(note);
      }

      main.appendChild(icon);
      main.appendChild(info);

      var actions = document.createElement("div");
      actions.className = "vault-actions";

      var revBtn = document.createElement("button");
      revBtn.type = "button";
      revBtn.className = "btn ghost";
      revBtn.textContent = MB.t(isShown ? "settings.autofill.hide" : "settings.autofill.reveal");
      revBtn.addEventListener("click", function () {
        revealedIds[item.id] = !revealedIds[item.id];
        renderList();
      });

      var copyBtn = document.createElement("button");
      copyBtn.type = "button";
      copyBtn.className = "btn";
      copyBtn.textContent = MB.t("settings.autofill.copy");
      copyBtn.addEventListener("click", function () {
        if (!item.password) return;
        MB.send({ cmd: "copySecret", text: item.password });
        copyBtn.textContent = MB.t("settings.autofill.copied");
        clearTimeout(copyBtn._t);
        copyBtn._t = setTimeout(function () {
          copyBtn.textContent = MB.t("settings.autofill.copy");
        }, 1400);
      });

      var editBtn = document.createElement("button");
      editBtn.type = "button";
      editBtn.className = "btn ghost";
      editBtn.textContent = MB.t("settings.autofill.edit");
      editBtn.disabled = isPrivate;
      editBtn.addEventListener("click", function () { openForm(item); });

      var delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "btn ghost danger";
      delBtn.textContent = MB.t("settings.autofill.delete");
      delBtn.disabled = isPrivate;
      delBtn.addEventListener("click", function () {
        MB.send({ cmd: "vaultDeletePassword", id: item.id });
      });

      actions.appendChild(revBtn);
      actions.appendChild(copyBtn);
      actions.appendChild(editBtn);
      actions.appendChild(delBtn);

      row.appendChild(main);
      row.appendChild(actions);
      listEl.appendChild(row);
    });
  }

  // ------------------------------------------------------------------
  // Event Handlers
  // ------------------------------------------------------------------

  addBtn.addEventListener("click", function () { openForm(null); });
  $("pw-cancel").addEventListener("click", closeForm);
  passToggle.addEventListener("click", function () {
    var show = passInput.type === "password";
    passInput.type = show ? "text" : "password";
    passToggle.textContent = MB.t(show ? "settings.autofill.hide" : "settings.autofill.reveal");
  });
  originInput.addEventListener("input", function () { originInput.classList.remove("invalid"); });

  $("pw-save").addEventListener("click", function () {
    var raw = originInput.value.trim();
    if (!raw) {
      originInput.classList.add("invalid");
      originInput.focus();
      return;
    }
    var origin = /^https?:\/\//i.test(raw) ? raw : ("https://" + raw);
    MB.send({
      cmd: "vaultSavePassword",
      entry: {
        id: editingId,
        origin: origin,
        username: userInput.value.trim(),
        password: passInput.value,
        note: noteInput.value.trim(),
        createdAt: 0,
        updatedAt: 0,
      },
    });
  });

  searchInput.addEventListener("input", renderList);

  importBtn.addEventListener("click", function () { importFile.click(); });
  importFile.addEventListener("change", function (e) {
    var file = e.target.files && e.target.files[0];
    e.target.value = "";
    if (!file) return;
    var reader = new FileReader();
    reader.onload = function () {
      if (typeof reader.result === "string") {
        MB.send({ cmd: "vaultImportPasswordsCsv", csv: reader.result });
      }
    };
    reader.readAsText(file);
  });

  exportBtn.addEventListener("click", function () {
    openModal({
      mode: "checkbox",
      tone: "primary",
      title: MB.t("settings.autofill.exportCsv"),
      desc: MB.t("settings.autofill.exportCsvWarning"),
      ackLabel: MB.t("modal.clearAcknowledge"),
      confirmLabel: MB.t("settings.autofill.exportCsv"),
      onConfirm: function () {
        MB.send({ cmd: "vaultExportPasswordsCsv" });
      },
    });
  });

  clearAllBtn.addEventListener("click", function () {
    var word = MB.t("modal.confirmWordDelete");
    openModal({
      mode: "type",
      title: MB.t("settings.autofill.clearPasswords"),
      desc: MB.t("passwords.subtitle"),
      word: word,
      confirmLabel: MB.t("modal.confirmAction"),
      onConfirm: function () {
        MB.send({ cmd: "vaultClearPasswords", confirm: "DELETE" });
      },
    });
  });

  // ------------------------------------------------------------------
  // Locale & Rust IPC
  // ------------------------------------------------------------------

  function upsert(arr, item) {
    if (!item) return arr;
    var found = false;
    var next = arr.map(function (el) {
      if (el.id === item.id) {
        found = true;
        return item;
      }
      return el;
    });
    if (!found) next.unshift(item);
    return next;
  }

  window.mbOnLocaleChange = function () {
    document.title = MB.t("passwords.title");
    renderNav();
    renderList();
  };

  window.mbReceive = function (msg) {
    if (!msg) return;

    if (msg.type === "locale" && msg.strings) {
      MB.setLocale(msg.strings, msg.meta || {});
      return;
    }

    if (msg.type === "state") {
      if (msg.appearance) MB.applyAppearance(msg.appearance);
      if (typeof msg.isPrivate === "boolean") isPrivate = msg.isPrivate;
      renderPrivateState();
      return;
    }

    if (msg.type === "vaultData") {
      if (typeof msg.isPrivate === "boolean") isPrivate = msg.isPrivate;
      entries = msg.ok && Array.isArray(msg.passwords) ? msg.passwords : [];
      renderPrivateState();
      renderList();
      return;
    }

    if (msg.type === "vaultSaved" && msg.kind === "password") {
      if (msg.ok) {
        entries = upsert(entries, msg.entry);
        closeForm();
        renderList();
        toast(MB.t("settings.saved"));
      } else {
        toast(msg.error || MB.t("settings.privacy.clearFailed"));
      }
      return;
    }

    if (msg.type === "vaultDeleted" && msg.kind === "password") {
      if (msg.ok) {
        entries = entries.filter(function (x) { return x.id !== msg.id; });
        renderList();
        toast(MB.t("settings.saved"));
      }
      return;
    }

    if (msg.type === "vaultCleared") {
      if (msg.ok) {
        entries = [];
        renderList();
        toast(MB.t("settings.privacy.cleared"));
      }
      return;
    }

    if (msg.type === "vaultImportResult") {
      if (msg.ok) {
        toast(MB.t("settings.autofill.csvImported", {
          added: msg.imported || 0,
          skipped: msg.skipped || 0,
        }));
        MB.send({ cmd: "vaultList" });
      } else {
        toast(MB.t("settings.migration.importFailed", { error: msg.error || "" }));
      }
      return;
    }

    if (msg.type === "vaultExportResult") {
      if (msg.ok) {
        toast(MB.t("settings.autofill.csvExported", { path: msg.path || msg.fileName || "" }));
      } else {
        toast(MB.t("settings.migration.importFailed", { error: msg.error || "" }));
      }
      return;
    }

    if (msg.type === "secretCopied") {
      toast(MB.t("settings.autofill.copied"));
    }
  };

  document.title = MB.t("passwords.title");
  MB.applyI18n();
  renderNav();
  renderList();
  MB.send({ cmd: "getState" });
  MB.send({ cmd: "vaultList" });
})();
