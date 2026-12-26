// app.js - Loom Notes UI logic. All RPC calls go through window.loom.rpc.
// Note data is rendered exclusively with textContent and DOM nodes.
(function () {
  "use strict";

  var state = {
    notes: [],
    selected: null,
    listSeq: 0,
    exporting: false
  };

  function byId(id) {
    return document.getElementById(id);
  }

  function setStatus(message) {
    var node = byId("status-msg");
    if (node) {
      node.textContent = message;
    }
  }

  function errorText(error) {
    if (error && typeof error.message === "string" && error.message.length > 0) {
      return error.message;
    }
    return "request failed";
  }

  function formatTime(ms) {
    if (typeof ms !== "number" || !isFinite(ms) || ms <= 0) {
      return "";
    }
    var date = new Date(ms);
    if (isNaN(date.getTime())) {
      return "";
    }
    return date.toLocaleString(undefined, {
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit"
    });
  }

  function displayTitle(note) {
    var title = typeof note.title === "string" ? note.title.trim() : "";
    return title.length > 0 ? title : "(untitled)";
  }

  function currentQuery() {
    var input = byId("search-input");
    return input ? input.value : "";
  }

  function renderList() {
    var list = byId("notes-list");
    if (!list) {
      return;
    }
    while (list.firstChild) {
      list.removeChild(list.firstChild);
    }
    if (state.notes.length === 0) {
      var empty = document.createElement("p");
      empty.className = "empty-state";
      empty.textContent = currentQuery().trim().length > 0
        ? "No notes match your search."
        : "No notes yet. Press New Note to start.";
      list.appendChild(empty);
      return;
    }
    state.notes.forEach(function (note) {
      var item = document.createElement("button");
      item.type = "button";
      item.className = "note-item";
      item.dataset.noteId = String(note.id);
      if (state.selected && state.selected.id === note.id) {
        item.classList.add("is-selected");
        item.setAttribute("aria-current", "true");
      }
      var title = document.createElement("span");
      title.className = "note-item-title";
      title.textContent = displayTitle(note);
      var meta = document.createElement("span");
      meta.className = "note-item-meta";
      meta.textContent = formatTime(note.updated_ms);
      item.appendChild(title);
      item.appendChild(meta);
      item.addEventListener("click", function () {
        selectNote(note);
      });
      list.appendChild(item);
    });
  }

  function renderEditor() {
    var titleInput = byId("note-title");
    var bodyInput = byId("note-body");
    var deleteBtn = byId("delete-note-btn");
    var hasSelection = state.selected !== null;
    if (titleInput) {
      titleInput.value = hasSelection ? state.selected.title : "";
    }
    if (bodyInput) {
      bodyInput.value = hasSelection ? state.selected.body : "";
    }
    if (deleteBtn) {
      deleteBtn.disabled = !hasSelection;
    }
  }

  function selectNote(note) {
    state.selected = {
      id: note.id,
      title: typeof note.title === "string" ? note.title : "",
      body: typeof note.body === "string" ? note.body : "",
      updated_ms: note.updated_ms
    };
    renderEditor();
    renderList();
    setStatus("Editing note #" + note.id);
  }

  function startNewNote() {
    state.selected = null;
    renderEditor();
    renderList();
    var titleInput = byId("note-title");
    if (titleInput) {
      titleInput.focus();
    }
    setStatus("New note");
  }

  async function reloadList() {
    state.listSeq += 1;
    var seq = state.listSeq;
    var query = currentQuery();
    var result;
    if (query.trim().length > 0) {
      result = await window.loom.rpc("notes.search", { query: query });
      if (seq !== state.listSeq) {
        return;
      }
      state.notes = Array.isArray(result.results) ? result.results : [];
    } else {
      result = await window.loom.rpc("notes.list", {});
      if (seq !== state.listSeq) {
        return;
      }
      state.notes = Array.isArray(result.notes) ? result.notes : [];
    }
    if (state.selected !== null) {
      for (var i = 0; i < state.notes.length; i += 1) {
        if (state.notes[i].id === state.selected.id) {
          state.selected.updated_ms = state.notes[i].updated_ms;
          break;
        }
      }
    }
    renderList();
  }

  async function saveNote() {
    var titleInput = byId("note-title");
    var bodyInput = byId("note-body");
    var title = titleInput ? titleInput.value : "";
    var body = bodyInput ? bodyInput.value : "";
    if (title.trim().length === 0 && body.trim().length === 0) {
      setStatus("Add a title or body first");
      return;
    }
    var saveBtn = byId("save-note-btn");
    if (saveBtn) {
      saveBtn.disabled = true;
    }
    try {
      if (state.selected === null) {
        var created = await window.loom.rpc("notes.create", { title: title, body: body });
        state.selected = { id: created.id, title: title, body: body, updated_ms: 0 };
        await reloadList();
        var fresh = null;
        for (var i = 0; i < state.notes.length; i += 1) {
          if (state.notes[i].id === created.id) {
            fresh = state.notes[i];
            break;
          }
        }
        if (fresh !== null) {
          selectNote(fresh);
        } else {
          renderEditor();
          renderList();
        }
        setStatus("Note created");
      } else {
        var noteId = state.selected.id;
        await window.loom.rpc("notes.update", { id: noteId, title: title, body: body });
        state.selected = { id: noteId, title: title, body: body, updated_ms: Date.now() };
        await reloadList();
        renderEditor();
        renderList();
        setStatus("Note saved");
      }
    } catch (error) {
      setStatus("Save failed: " + errorText(error));
    } finally {
      if (saveBtn) {
        saveBtn.disabled = false;
      }
    }
  }

  async function deleteNote() {
    if (state.selected === null) {
      setStatus("No note selected");
      return;
    }
    var noteId = state.selected.id;
    var deleteBtn = byId("delete-note-btn");
    if (deleteBtn) {
      deleteBtn.disabled = true;
    }
    try {
      await window.loom.rpc("notes.delete", { id: noteId });
      state.selected = null;
      renderEditor();
      await reloadList();
      setStatus("Note deleted");
    } catch (error) {
      if (deleteBtn) {
        deleteBtn.disabled = false;
      }
      setStatus("Delete failed: " + errorText(error));
    }
  }

  function sleep(ms) {
    return new Promise(function (resolve) {
      window.setTimeout(resolve, ms);
    });
  }

  async function runExport() {
    if (state.exporting) {
      return;
    }
    state.exporting = true;
    var exportBtn = byId("export-btn");
    var exportStatus = byId("export-status");
    if (exportBtn) {
      exportBtn.disabled = true;
    }
    if (exportStatus) {
      exportStatus.textContent = "Exporting...";
    }
    setStatus("Export started");
    try {
      await window.loom.rpc("export.start", {});
      var finished = false;
      for (var attempt = 0; attempt < 80; attempt += 1) {
        await sleep(100);
        var status = await window.loom.rpc("export.status", {});
        if (status && status.done === true) {
          finished = true;
          if (exportStatus) {
            exportStatus.textContent = "Exported: " + (status.path || "export.json");
          }
          setStatus("Export complete");
          break;
        }
      }
      if (!finished) {
        if (exportStatus) {
          exportStatus.textContent = "Export timed out";
        }
        setStatus("Export timed out");
      }
    } catch (error) {
      if (exportStatus) {
        exportStatus.textContent = "Export failed";
      }
      setStatus("Export failed: " + errorText(error));
    } finally {
      state.exporting = false;
      if (exportBtn) {
        exportBtn.disabled = false;
      }
    }
  }

  function wire() {
    var newBtn = byId("new-note-btn");
    if (newBtn) {
      newBtn.addEventListener("click", startNewNote);
    }
    var saveBtn = byId("save-note-btn");
    if (saveBtn) {
      saveBtn.addEventListener("click", saveNote);
    }
    var deleteBtn = byId("delete-note-btn");
    if (deleteBtn) {
      deleteBtn.addEventListener("click", deleteNote);
    }
    var exportBtn = byId("export-btn");
    if (exportBtn) {
      exportBtn.addEventListener("click", runExport);
    }
    var searchInput = byId("search-input");
    if (searchInput) {
      searchInput.addEventListener("input", function () {
        reloadList().catch(function (error) {
          setStatus("Search failed: " + errorText(error));
        });
      });
    }
  }

  async function init() {
    wire();
    renderEditor();
    try {
      var version = await window.loom.rpc("app.version", {});
      var versionNode = byId("app-version");
      if (versionNode && version && typeof version.version === "string") {
        versionNode.textContent = version.version;
      }
    } catch (error) {
      setStatus("Version check failed: " + errorText(error));
    }
    try {
      await reloadList();
      if (state.notes.length > 0) {
        setStatus("Loaded " + state.notes.length + " note" + (state.notes.length === 1 ? "" : "s"));
      } else {
        setStatus("Ready");
      }
    } catch (error) {
      setStatus("Load failed: " + errorText(error));
    }
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init);
  } else {
    init();
  }
})();
