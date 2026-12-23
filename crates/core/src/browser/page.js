// Runs in a world of its own beside the page's scripts, which cannot see it.
globalThis.loriner ??= (() => {
  let refs = [];
  const SKIP = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "HEAD", "SVG"]);
  const ROLES = new Set(["button", "link", "checkbox", "radio", "tab", "menuitem", "menuitemcheckbox", "menuitemradio", "option", "switch", "combobox", "textbox", "searchbox", "slider", "spinbutton", "treeitem"]);
  const squeeze = (t) => t.replace(/\s+/g, " ").trim();
  const seen = (e) => e.checkVisibility({ visibilityProperty: true, contentVisibilityAuto: false });
  const named = (e) => {
    const by = (e.getAttribute("aria-labelledby") ?? "").split(/\s+/).map((i) => i && e.getRootNode().getElementById?.(i)?.textContent).filter(Boolean).join(" ");
    return squeeze(by || e.getAttribute("aria-label") || [...(e.labels ?? [])].map((l) => l.innerText).join(" ") || e.getAttribute("placeholder") || e.getAttribute("title") || e.name || "");
  };
  const kind = (e) => {
    const role = e.getAttribute("role");
    switch (e.tagName) {
      case "A": return e.hasAttribute("href") ? "link" : null;
      case "BUTTON": case "SUMMARY": return "button";
      case "SELECT": return "select";
      case "TEXTAREA": return "field";
      case "INPUT": return ["button", "submit", "reset", "image"].includes(e.type) ? "button" : ["checkbox", "radio", "file"].includes(e.type) ? e.type : e.type === "hidden" ? null : "field";
    }
    if (ROLES.has(role)) return role;
    if (e.isContentEditable && !e.parentElement?.isContentEditable) return "field";
    return e.hasAttribute("onclick") || (e.tabIndex >= 0 && e.hasAttribute("tabindex") && getComputedStyle(e).cursor === "pointer") ? "button" : null;
  };
  const about = (e, k) => {
    const q = (s) => JSON.stringify(s);
    const off = e.disabled || e.getAttribute("aria-disabled") === "true" ? ", disabled" : "";
    if (k === "field") {
      const value = e.type === "password" ? (e.value ? "(hidden)" : "") : e.value ?? e.innerText;
      return `field ${q(named(e))}${e.type && !["text", "textarea"].includes(e.type) ? ` (${e.type})` : ""} = ${q(value.slice(0, 2000))}${off}`;
    }
    if (k === "select") return `select ${q(named(e))} = ${q(squeeze(e.selectedOptions[0]?.text ?? ""))} of ${[...e.options].slice(0, 60).map((o) => q(squeeze(o.text))).join(", ")}${off}`;
    if (k === "file") return `file ${q(named(e))}${off}`;
    const on = e.checked ?? { true: true, false: false }[e.getAttribute("aria-checked") ?? e.getAttribute("aria-selected") ?? e.getAttribute("aria-expanded")];
    const state = on === undefined ? "" : on ? ", on" : ", off";
    const text = squeeze(["checkbox", "radio"].includes(k) ? named(e) : e.innerText || e.value || named(e) || e.querySelector?.("img[alt]")?.alt || "");
    return `${k}: ${text.slice(0, 300)}${state}${off}`;
  };
  const read = (root) => {
    refs = [];
    const out = [];
    let line = "";
    const flush = () => { const t = line.replace(/[ \t\r\f\v\u00a0]+/g, " ").trim(); if (t) out.push(t); line = ""; };
    const walk = (n) => {
      if (n.nodeType === 3) {
        if (n.parentElement && getComputedStyle(n.parentElement).whiteSpace.startsWith("pre")) {
          const [first, ...rest] = n.data.split("\n");
          line += first;
          for (const r of rest) { out.push(line); line = r; }
        } else line += n.data.replace(/\s+/g, " ");
        return;
      }
      if (n.nodeType !== 1 && n.nodeType !== 11) return;
      if (n.nodeType === 1) {
        if (SKIP.has(n.tagName.toUpperCase())) return;
        const style = getComputedStyle(n);
        if (style.display !== "contents" && !seen(n) && style.visibility !== "hidden") return;
        const k = style.visibility === "hidden" ? null : kind(n);
        const block = !style.display.startsWith("inline") && style.display !== "contents";
        if (block) flush();
        if (k) {
          refs.push(n);
          line += ` [${refs.length} ${about(n, k)}] `;
          // Large parts of a page can be one button. What is in it is read too.
          if (["link", "button"].includes(k) && n.querySelector("a[href],button,input,select,textarea")) (n.shadowRoot ?? n).childNodes.forEach(walk);
          if (block) flush();
          return;
        }
        if (/^H[1-6]$/.test(n.tagName)) line += "#".repeat(+n.tagName[1]) + " ";
        if (n.tagName === "LI") line += "- ";
        if (n.tagName === "BR") return flush();
        if (n.tagName === "IMG") { if (n.alt) line += ` (picture: ${squeeze(n.alt)}) `; return; }
        if (n.tagName === "CANVAS" || n.tagName === "VIDEO") line += ` (${n.tagName.toLowerCase()}) `;
        if (n.tagName === "IFRAME") {
          let inside = null;
          try { inside = n.contentDocument?.body; } catch {}
          if (inside) walk(inside); else line += ` (a page from elsewhere: ${n.src}) `;
          return flush();
        }
        if (n.tagName === "SLOT") { const a = n.assignedNodes(); (a.length ? a : n.childNodes).forEach(walk); return; }
        (n.shadowRoot ?? n).childNodes.forEach(walk);
        if (n.tagName === "TD" || n.tagName === "TH") line += " | ";
        else if (block) flush();
        return;
      }
      n.childNodes.forEach(walk);
    };
    walk(root);
    flush();
    return out.join("\n");
  };
  const find = (at) => {
    if (/^\d+$/.test(at)) {
      const e = refs[at - 1];
      if (!e) throw `there is no ${at}: read the page first`;
      if (!e.isConnected) throw `${at} is not on the page any more: read it again`;
      return e;
    }
    const e = document.querySelector(at);
    if (!e) throw `nothing on the page is ${at}`;
    return e;
  };
  // Where it is in the window, also when it lies in a frame.
  const place = (e) => {
    e.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    const r = [...e.getClientRects()].find((r) => r.width > 0 && r.height > 0);
    if (!r) throw "it cannot be seen, so it cannot be clicked";
    let x = r.left + r.width / 2, y = r.top + r.height / 2;
    const root = e.getRootNode();
    const top = (root.elementFromPoint ? root : document).elementFromPoint(x, y);
    if (top && top !== e && !e.contains(top) && !top.contains(e) && ![...(e.labels ?? [])].some((l) => l.contains(top)))
      throw `something lies on top of it: ${top.outerHTML.slice(0, 200)}`;
    for (let w = e.ownerDocument.defaultView; w && w !== window; w = w.parent) {
      const f = w.frameElement.getBoundingClientRect();
      x += f.left + w.frameElement.clientLeft;
      y += f.top + w.frameElement.clientTop;
    }
    return [x, y];
  };
  const BYVALUE = ["date", "time", "month", "week", "datetime-local", "color", "range"];
  // True: the text is to be written with the keyboard.
  const ready = (e, text) => {
    const tell = () => ["input", "change"].forEach((t) => e.dispatchEvent(new Event(t, { bubbles: true })));
    if (e.tagName === "SELECT") {
      const o = [...e.options].find((o) => squeeze(o.text) === squeeze(text)) ?? [...e.options].find((o) => o.value === text);
      if (!o) throw `there is no such choice: ${text}`;
      e.value = o.value;
      tell();
      return false;
    }
    if (e.tagName === "INPUT" && BYVALUE.includes(e.type)) {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(e, text);
      if (e.value !== text) throw `the field does not take ${text}: it is of the kind ${e.type}`;
      tell();
      return false;
    }
    e.focus();
    if (e.select) e.select();
    else if (e.isContentEditable) getSelection().selectAllChildren(e);
    else throw "it is not a field";
    return true;
  };
  return { read: (at) => read(find(at)), place: (at) => place(find(at)), ready: (at, text) => ready(find(at), text), find };
})();
