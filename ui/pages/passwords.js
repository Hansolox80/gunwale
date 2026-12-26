// Passwords page: saved logins in the local encrypted vault. Never touches the
// network and stays locked in private windows.
(function () {
  "use strict";

  var MB = window.MB;
  var L = window.MBList;
  var el = L.el;
  var $ = function (id) { return document.getElementById(id); };

  var isPrivate = false;
  var entries = [];
  var text = "";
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
  var empty = $("empty");
  var importBtn = $("pw-import-csv");
  var importFile = $("pw-import-csv-file");
  var exportBtn = $("pw-export-csv");
  var clearAllBtn = $("pw-clear-all");
  var privateNotice = $("pw-private-notice");

  // Modal elements
  var modalBackdrop = $("modal-backdrop");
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

  function toast(message) {
    var node = $("toast");
    node.textContent = message;
    node.classList.add("show");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(function () { node.classList.remove("show"); }, 1800);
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
    modalConfirm.className = opts.tone === "primary" ? "btn primary" : "btn confirm";

    modalCheckRow.hidden = opts.mode !== "checkbox";
    modalTypeRow.hidden = opts.mode !== "type";
    if (opts.mode === "checkbox") {
      modalAck.checked = false;
      modalAckLabel.textContent = opts.ackLabel || "";
    } else if (opts.mode === "type") {
      modalTypeLabel.textContent = MB.t("modal.typeToConfirm", { word: opts.word || "" });
      modalTypeInput.value = "";
      modalTypeInput.placeholder = opts.word || "";
    }

    updateModalState();
    modalBackdrop.hidden = false;
    (opts.mode === "type" ? modalTypeInput : opts.mode === "checkbox" ? modalAck : modalCancel).focus();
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
  modalBackdrop.addEventListener("mousedown", function (e) {
    if (e.target === modalBackdrop) e.preventDefault(); // the focus stays in the dialog
  });
  // Not with the second click of a double click, which opened the dialog.
  modalBackdrop.addEventListener("click", MB.single(function (e) {
    if (e.target === modalBackdrop) closeModal();
  }));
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
    exportBtn.disabled = clearAllBtn.disabled = isPrivate || !entries.length;
    if (isPrivate) closeForm();
  }

  function matches(item) {
    return !text || [item.origin, item.username, item.note].some(function (v) {
      return (v || "").toLowerCase().indexOf(text) !== -1;
    });
  }

  function row(item) {
    var host = MB.hostOf(item.origin) || item.origin || "";
    var node = el("div", "list-row is-active");
    node.appendChild(L.siteIcon(item.origin, host));

    var texts = el("span", "row-text");
    var title = el("span", "row-title", host);
    title.title = item.origin || "";
    texts.appendChild(title);
    if (item.username) texts.appendChild(el("span", "row-detail", item.username));
    if (item.note) texts.appendChild(el("span", "row-detail", item.note));
    node.appendChild(texts);

    var secret = el("span", "row-secret");
    node.appendChild(secret);

    var shown = false;
    var actions = el("span", "row-actions");
    var reveal = L.iconButton("eye", "settings.autofill.reveal", function () { show(!shown); });
    var copy = L.iconButton("copy", "settings.autofill.copy", function () {
      if (!item.password) return;
      MB.send({ cmd: "copySecret", text: item.password });
      copy.replaceChildren(L.icon("check"));
      clearTimeout(copy._t);
      copy._t = setTimeout(function () { copy.replaceChildren(L.icon("copy")); }, 1400);
    });
    var edit = L.iconButton("edit", "settings.autofill.edit", function () { openForm(item); });
    var remove = L.iconButton("trash", "settings.autofill.delete", function () {
      openModal({
        title: MB.t("modal.deleteItemTitle", { name: host }),
        desc: MB.t("modal.deleteVaultItemDesc"),
        confirmLabel: MB.t("modal.delete"),
        onConfirm: function () { MB.send({ cmd: "vaultDeletePassword", id: item.id }); },
      });
    });
    edit.disabled = remove.disabled = isPrivate;
    [reveal, copy, edit, remove].forEach(function (b) { actions.appendChild(b); });
    node.appendChild(actions);

    function show(on) {
      shown = on;
      secret.textContent = on ? (item.password || "") : "••••••••••";
      secret.classList.toggle("revealed", on);
      reveal.title = MB.t(on ? "settings.autofill.hide" : "settings.autofill.reveal");
      reveal.setAttribute("aria-label", reveal.title);
      reveal.replaceChildren(L.icon(on ? "eyeOff" : "eye"));
    }
    show(false);
    return node;
  }

  function renderList() {
    var visible = entries.filter(matches);
    listEl.textContent = "";
    if (visible.length) {
      var card = el("div", "card list-card");
      visible.forEach(function (item) { card.appendChild(row(item)); });
      listEl.appendChild(card);
    }
    empty.hidden = visible.length > 0;
    empty.textContent = MB.t(text ? "passwords.noResults" : "passwords.empty");
    exportBtn.disabled = clearAllBtn.disabled = isPrivate || !entries.length;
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

  L.bindSearch(searchInput, function (value) {
    text = value.toLowerCase();
    renderList();
  });

  function importFailed(error) {
    toast(MB.t("settings.migration.importFailed", { error: error || "" }));
  }

  importBtn.addEventListener("click", function () { importFile.click(); });
  importFile.addEventListener("change", function (e) {
    var file = e.target.files && e.target.files[0];
    e.target.value = "";
    if (!file) return;
    MB.readFile(file, function (csv) {
      MB.send({ cmd: "vaultImportPasswordsCsv", csv: csv });
    }, importFailed);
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
      desc: MB.t("passwords.clearAllBody"),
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
    var next = arr.map(function (x) {
      if (x.id !== item.id) return x;
      found = true;
      return item;
    });
    if (!found) next.unshift(item);
    return next;
  }

  L.initPage("passwords", renderList, function (msg) {
    if (msg.type === "state") {
      if (typeof msg.isPrivate === "boolean") isPrivate = msg.isPrivate;
      renderPrivateState();
      return;
    }

    if (msg.type === "vaultData") {
      if (typeof msg.isPrivate === "boolean") isPrivate = msg.isPrivate;
      entries = msg.ok && Array.isArray(msg.passwords) ? msg.passwords : [];
      renderPrivateState();
      renderList();
      if (!msg.ok) toast(msg.error || MB.t("settings.autofill.actionFailed"));
      else if (msg.damaged) toast(MB.t("passwords.someDamaged"));
      return;
    }

    if (msg.type === "vaultSaved" && msg.kind === "password") {
      if (msg.ok) {
        entries = upsert(entries, msg.entry);
        closeForm();
        renderList();
        toast(MB.t("settings.saved"));
      } else {
        toast(msg.error || MB.t("settings.autofill.actionFailed"));
      }
      return;
    }

    if (msg.type === "vaultDeleted" && msg.kind === "password") {
      if (msg.ok) {
        entries = entries.filter(function (x) { return x.id !== msg.id; });
        renderList();
        toast(MB.t("settings.saved"));
      } else {
        toast(msg.error || MB.t("settings.autofill.actionFailed"));
      }
      return;
    }

    if (msg.type === "vaultCleared") {
      if (msg.ok) {
        entries = [];
        renderList();
        toast(MB.t("settings.privacy.cleared"));
      } else {
        toast(msg.error || MB.t("settings.autofill.actionFailed"));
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
        importFailed(msg.error);
      }
      return;
    }

    if (msg.type === "importFailed") {
      importFailed(msg.error);
      return;
    }

    if (msg.type === "vaultExportResult") {
      if (msg.ok) {
        toast(MB.t("settings.autofill.csvExported", { path: msg.path || "" }));
      } else {
        toast(MB.t("settings.migration.exportFailed", { error: msg.error || "" }));
      }
      return;
    }

    if (msg.type === "secretCopied") {
      toast(MB.t(msg.ok ? "settings.autofill.copied" : "settings.autofill.actionFailed"));
    }
  });

  var pages = MB.meta.pages || {};
  if (pages.settings) $("open-autofill-settings").href = pages.settings + "#autofill";
  MB.send({ cmd: "getState" });
  MB.send({ cmd: "vaultList" });
})();
