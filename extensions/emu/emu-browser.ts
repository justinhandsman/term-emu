// emu-browser — first-class, ego-browser-grade automation for TermEmu's built-in Meridian Browser.
// Drives the live macOS WKWebView through TERM_EMU_BROWSER_URL (with auto-open via TERMEMU_BRIDGE_URL).
import { announce, bridge, loadEmuSettings, text } from "./lib/emu.ts";

export const BROWSER_ACTIONS = [
	"goto",
	"open",
	"snapshot",
	"screenshot",
	"state",
	"click",
	"dblclick",
	"hover",
	"fill",
	"type",
	"press",
	"select_option",
	"check",
	"uncheck",
	"focus",
	"drag_and_drop",
	"scroll",
	"mouse_click",
	"evaluate",
	"fetch",
	"text",
	"html",
	"console",
	"wait_for_selector",
	"wait_for_text",
	"wait_for_url",
	"wait_for_function",
	"wait_for_load",
	"wait",
	"back",
	"forward",
	"reload",
	"tabs",
	"new_tab",
	"select_tab",
	"close_tab",
	"bookmarks",
	"bookmark_add",
	"batch",
] as const;

export type BrowserAction = (typeof BROWSER_ACTIONS)[number];

type HttpResult = { ok: boolean; status: number; data: any };

const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));

export async function browserHttp(
	method: "GET" | "POST",
	path: string,
	body?: unknown,
	env: Record<string, string | undefined> = process.env,
): Promise<HttpResult> {
	const base = env.TERM_EMU_BROWSER_URL?.trim();
	const token = env.TERM_EMU_BROWSER_TOKEN?.trim();
	if (!base || !token) {
		return {
			ok: false,
			status: 0,
			data: { error: "Meridian Browser control bridge (TERM_EMU_BROWSER_URL) is not available in this session" },
		};
	}
	try {
		const res = await fetch(base.replace(/\/$/, "") + path, {
			method,
			headers: {
				Authorization: `Bearer ${token}`,
				"Content-Type": "application/json",
			},
			body: body === undefined ? undefined : JSON.stringify(body),
		});
		let data: any = null;
		try {
			data = await res.json();
		} catch {
			data = null;
		}
		return { ok: res.ok, status: res.status, data };
	} catch (err) {
		return { ok: false, status: 0, data: { error: String(err) } };
	}
}

/** Shared in-page DOM runtime injected lazily by `snapshot` and selector actions. */
export const MERIDIAN_DOM_RUNTIME_JS = String.raw`
(function() {
  if (window.__meridianDom && window.__meridianDom.version === 2) return window.__meridianDom;

  // Lightweight console & uncaught-error ring buffer
  if (!window.__meridianConsole) {
    const logs = [];
    const push = (level, parts) => {
      try {
        const msg = parts.map((p) => {
          if (typeof p === "string") return p;
          try { return JSON.stringify(p); } catch { return String(p); }
        }).join(" ").slice(0, 600);
        logs.push({ ts: Date.now(), level, text: msg });
        if (logs.length > 80) logs.splice(0, logs.length - 80);
      } catch {}
    };
    for (const lvl of ["log", "info", "warn", "error"]) {
      const orig = console[lvl];
      if (typeof orig === "function") {
        console[lvl] = function(...args) {
          push(lvl, args);
          return orig.apply(this, args);
        };
      }
    }
    window.addEventListener("error", (ev) => {
      push("uncaught_error", [ev.message || "Error", ev.filename ? ev.filename + ":" + ev.lineno : ""]);
    });
    window.addEventListener("unhandledrejection", (ev) => {
      push("unhandled_rejection", [String(ev.reason || "Promise rejected")]);
    });
    window.__meridianConsole = logs;
  }

  const norm = (s) => String(s || "").replace(/\s+/g, " ").trim();

  const isVisible = (el) => {
    if (!el || el.nodeType !== 1) return false;
    if (el.id === "__meridian_agent_haze" || (el.closest && el.closest("#__meridian_agent_haze"))) {
      return false;
    }
    const style = window.getComputedStyle(el);
    if (!style || style.display === "none" || style.visibility === "hidden" || parseFloat(style.opacity || "1") === 0) {
      return false;
    }
    const rect = el.getBoundingClientRect();
    return rect.width > 0 || rect.height > 0;
  };

  const inViewport = (el) => {
    const rect = el.getBoundingClientRect();
    const vw = window.innerWidth || document.documentElement.clientWidth || 1280;
    const vh = window.innerHeight || document.documentElement.clientHeight || 800;
    return rect.bottom >= -20 && rect.top <= vh + 20 && rect.right >= -20 && rect.left <= vw + 20;
  };

  const implicitRole = (el) => {
    const explicit = el.getAttribute && el.getAttribute("role");
    if (explicit) return explicit.trim().toLowerCase();
    const tag = (el.tagName || "").toLowerCase();
    if (tag === "a" && el.hasAttribute("href")) return "link";
    if (tag === "button" || tag === "summary") return "button";
    if (tag === "select") return "combobox";
    if (tag === "textarea") return "textbox";
    if (tag === "input") {
      const t = (el.getAttribute("type") || "text").toLowerCase();
      if (t === "checkbox") return "checkbox";
      if (t === "radio") return "radio";
      if (t === "submit" || t === "button" || t === "reset") return "button";
      if (t === "search") return "searchbox";
      if (t === "range") return "slider";
      return "textbox";
    }
    if (/^h[1-6]$/.test(tag)) return "heading";
    if (tag === "img") return "img";
    if (tag === "nav") return "navigation";
    if (tag === "main") return "main";
    if (tag === "form") return "form";
    if (tag === "ul" || tag === "ol") return "list";
    if (tag === "li") return "listitem";
    if (tag === "dialog") return "dialog";
    if (tag === "iframe") return "iframe";
    if (el.isContentEditable) return "textbox";
    return tag;
  };

  const accessibleName = (el) => {
    if (!el || el.nodeType !== 1) return "";
    const aria = el.getAttribute("aria-label");
    if (aria) return norm(aria);
    const labelledBy = el.getAttribute("aria-labelledby");
    if (labelledBy) {
      const parts = labelledBy.split(/\s+/).map((id) => {
        const ref = el.ownerDocument?.getElementById(id);
        return ref ? norm(ref.innerText || ref.textContent) : "";
      }).filter(Boolean);
      if (parts.length) return parts.join(" ");
    }
    const tag = (el.tagName || "").toLowerCase();
    if (tag === "input" || tag === "textarea" || tag === "select") {
      if (el.labels && el.labels.length > 0) {
        const lbl = norm(Array.from(el.labels).map((l) => l.innerText || l.textContent).join(" "));
        if (lbl) return lbl;
      }
      if (el.placeholder) return norm(el.placeholder);
      if (tag === "input" && ["submit", "button", "reset"].includes((el.type || "").toLowerCase()) && el.value) {
        return norm(el.value);
      }
      if (el.name) return norm(el.name);
    }
    if (tag === "img") return norm(el.alt || el.title || "");
    const title = el.getAttribute("title");
    const txt = norm(el.innerText || el.textContent || "");
    if (txt) return txt.slice(0, 140);
    if (title) return norm(title);
    return "";
  };

  const isInteractive = (el) => {
    const tag = (el.tagName || "").toLowerCase();
    if (["a", "button", "input", "textarea", "select", "summary", "option"].includes(tag)) {
      if (tag === "input" && (el.type || "").toLowerCase() === "hidden") return false;
      return true;
    }
    if (el.isContentEditable) return true;
    const role = (el.getAttribute("role") || "").toLowerCase();
    if (["button", "link", "textbox", "searchbox", "checkbox", "radio", "switch", "tab", "menuitem", "option", "combobox", "slider"].includes(role)) {
      return true;
    }
    if (el.hasAttribute("onclick") || el.getAttribute("tabindex") === "0") return true;
    return false;
  };

  const collectRoots = (rootNode) => {
    const docs = [rootNode];
    const seen = new Set([rootNode]);
    const walk = (node) => {
      if (!node || !node.querySelectorAll) return;
      const all = node.querySelectorAll("*");
      for (let i = 0; i < all.length; i++) {
        const el = all[i];
        if (el.id === "__meridian_agent_haze") continue;
        if (el.shadowRoot && !seen.has(el.shadowRoot)) {
          seen.add(el.shadowRoot);
          docs.push(el.shadowRoot);
          walk(el.shadowRoot);
        }
        if ((el.tagName || "").toLowerCase() === "iframe") {
          try {
            const doc = el.contentDocument;
            if (doc && !seen.has(doc)) {
              seen.add(doc);
              docs.push(doc);
              walk(doc);
            }
          } catch {}
        }
      }
    };
    walk(rootNode);
    return docs;
  };

  const queryAllDeep = (selector, rootNode = document) => {
    const out = [];
    for (const r of collectRoots(rootNode)) {
      try {
        const list = r.querySelectorAll(selector);
        for (let i = 0; i < list.length; i++) out.push(list[i]);
      } catch {}
    }
    return out;
  };

  const resolve = (rawTarget) => {
    if (typeof rawTarget === "number") rawTarget = "@" + rawTarget;
    let sel = String(rawTarget ?? "").trim();
    if (!sel) throw new Error("Missing target selector or @ref");

    // Extract optional terminal '>> nth=N'
    let nth = null;
    const nthMatch = sel.match(/^(.*?)\s*>>\s*nth=(-?\d+)\s*$/);
    if (nthMatch) {
      sel = nthMatch[1].trim();
      nth = parseInt(nthMatch[2], 10);
    }

    // Snapshot ref: '@12' or 'ref=12'
    const refMatch = sel.match(/^(?:@|ref=)(\d+)$/i);
    if (refMatch) {
      const id = parseInt(refMatch[1], 10);
      const map = window.__meridianRefs;
      const el = map && map.get(id);
      if (!el || !el.isConnected) {
        throw new Error("Ref @" + id + " is stale or no longer in the DOM. Run action 'snapshot' to refresh refs.");
      }
      return el;
    }

    let matches = [];
    if (sel.startsWith("loc=css:") || sel.startsWith("css=")) {
      const css = sel.replace(/^(?:loc=css:|css=)/, "").trim();
      matches = queryAllDeep(css);
    } else if (sel.startsWith("loc=href:")) {
      const href = sel.slice("loc=href:".length).trim();
      matches = queryAllDeep("a[href]").filter((a) => a.href === href || a.getAttribute("href") === href || a.href.includes(href));
    } else if (sel.startsWith("loc=role:") || sel.startsWith("role=")) {
      const expr = sel.replace(/^(?:loc=role:|role=)/, "").trim();
      const m = expr.match(/^([a-z0-9_-]+)(?:\[name(\*?=)(['"])(.*?)\3\])?$/i);
      if (!m) throw new Error("Invalid role selector: " + sel);
      const wantRole = m[1].toLowerCase();
      const op = m[2];
      const wantName = m[4];
      const all = queryAllDeep("*");
      matches = all.filter((el) => {
        if (!isVisible(el)) return false;
        if (implicitRole(el) !== wantRole) return false;
        if (wantName !== undefined) {
          const got = accessibleName(el);
          if (op === "*=") return got.toLowerCase().includes(wantName.toLowerCase());
          return got.toLowerCase() === wantName.toLowerCase();
        }
        return true;
      });
    } else if (sel.startsWith("text=")) {
      const rawText = sel.slice(5).trim();
      const exact = (rawText.startsWith('"') && rawText.endsWith('"')) || (rawText.startsWith("'") && rawText.endsWith("'"));
      const needle = exact ? rawText.slice(1, -1) : norm(rawText).toLowerCase();
      const candidates = queryAllDeep("a,button,label,input,textarea,select,summary,[role],h1,h2,h3,h4,h5,h6,li,span,div,p,td,th");
      const matched = candidates.filter((el) => {
        if (!isVisible(el)) return false;
        const label = accessibleName(el);
        if (!label) return false;
        return exact ? label === needle : label.toLowerCase().includes(needle);
      });
      // Prefer innermost / interactive nodes so wrapper divs don't cause false ambiguity
      const interactiveMatches = matched.filter((el) => isInteractive(el));
      const pool = interactiveMatches.length > 0 ? interactiveMatches : matched;
      matches = pool.filter((el) => !pool.some((other) => other !== el && el.contains(other)));
    } else if (sel.startsWith("xpath=")) {
      const xp = sel.slice(6).trim();
      const snap = document.evaluate(xp, document, null, XPathResult.ORDERED_NODE_SNAPSHOT_TYPE, null);
      for (let i = 0; i < snap.snapshotLength; i++) matches.push(snap.snapshotItem(i));
    } else {
      // Support terminal ':has-text("...")' and ':text-is("...")'
      const pseudo = sel.match(/^(.*?):(has-text|text-is)\((['"])(.*?)\3\)$/);
      if (pseudo) {
        const baseCss = pseudo[1].trim() || "*";
        const kind = pseudo[2];
        const needle = pseudo[4];
        matches = queryAllDeep(baseCss).filter((el) => {
          if (!isVisible(el)) return false;
          const label = accessibleName(el);
          return kind === "text-is" ? label === needle : label.toLowerCase().includes(needle.toLowerCase());
        });
      } else {
        matches = queryAllDeep(sel);
      }
    }

    const visible = matches.filter((el) => isVisible(el));
    const finalList = visible.length > 0 ? visible : matches;
    if (finalList.length === 0) {
      throw new Error("Element not found for selector: " + rawTarget);
    }
    if (nth !== null) {
      const idx = nth < 0 ? finalList.length + nth : nth;
      if (idx < 0 || idx >= finalList.length) {
        throw new Error("nth=" + nth + " out of range for " + finalList.length + " matches of " + rawTarget);
      }
      return finalList[idx];
    }
    if (finalList.length > 1) {
      const previews = finalList.slice(0, 4).map((el, i) => "#" + i + " " + implicitRole(el) + ' "' + accessibleName(el).slice(0, 40) + '"');
      throw new Error("Selector matched " + finalList.length + " elements (" + previews.join(", ") + "). Use a @ref, narrower selector, or '>> nth=0'.");
    }
    return finalList[0];
  };

  const setNativeValue = (el, val) => {
    const tag = (el.tagName || "").toLowerCase();
    const proto = tag === "textarea"
      ? window.HTMLTextAreaElement?.prototype
      : tag === "select"
        ? window.HTMLSelectElement?.prototype
        : window.HTMLInputElement?.prototype;
    const desc = proto && Object.getOwnPropertyDescriptor(proto, "value");
    if (desc && typeof desc.set === "function") {
      desc.set.call(el, val);
    } else if (el.isContentEditable) {
      el.textContent = val;
    } else {
      el.value = val;
    }
  };

  const snapshot = (opts = {}) => {
    const scope = opts.scope || "viewport";
    const maxNodes = Math.min(Math.max(opts.maxNodes || 260, 20), 600);
    let rootEl = document.body || document.documentElement;
    if (scope === "subtree" && opts.root) {
      rootEl = resolve(opts.root);
    }
    const refs = new Map();
    window.__meridianRefs = refs;
    let nextRef = 1;
    const lines = [];
    const vw = window.innerWidth || document.documentElement.clientWidth || 1280;
    const vh = window.innerHeight || document.documentElement.clientHeight || 800;
    lines.push('page "' + norm(document.title || "Untitled") + '" (' + location.href + ") [viewport " + vw + "x" + vh + ", scrollY=" + Math.round(window.scrollY || 0) + "]");

    let omittedBelow = 0;
    const visit = (node, depth) => {
      if (!node || lines.length >= maxNodes) return;
      if (node.nodeType !== 1) return;
      const el = node;
      const tag = (el.tagName || "").toLowerCase();
      if (["script", "style", "noscript", "svg", "path", "meta", "link", "head"].includes(tag)) return;
      if (!isVisible(el)) return;

      const within = scope === "full_page" || scope === "subtree" || inViewport(el);
      const role = implicitRole(el);
      const interactive = isInteractive(el);
      const indent = "  ".repeat(Math.min(depth, 6));

      if (interactive) {
        if (!within) {
          omittedBelow++;
          return;
        }
        const refId = nextRef++;
        refs.set(refId, el);
        const name = accessibleName(el).slice(0, 100);
        const attrs = ["@" + refId];
        if (tag === "input" || tag === "textarea") {
          const val = String(el.value ?? "");
          if (val) attrs.push("value=" + JSON.stringify(val.slice(0, 80)));
          if (el.type === "checkbox" || el.type === "radio") attrs.push(el.checked ? "[checked]" : "[unchecked]");
        } else if (tag === "select") {
          const opt = el.options && el.selectedIndex >= 0 ? el.options[el.selectedIndex] : null;
          if (opt) attrs.push("selected=" + JSON.stringify(norm(opt.text)));
        } else if (tag === "a" && el.getAttribute("href")) {
          attrs.push("href=" + JSON.stringify(el.getAttribute("href").slice(0, 100)));
        }
        if (el.disabled || el.getAttribute("aria-disabled") === "true") attrs.push("[disabled]");
        if (el.getAttribute("aria-selected") === "true") attrs.push("[selected]");
        if (el.getAttribute("aria-expanded") === "true") attrs.push("[expanded]");
        if (el.getAttribute("aria-checked") === "true") attrs.push("[checked]");
        if (document.activeElement === el) attrs.push("[focused]");
        lines.push(indent + role + (name ? " " + JSON.stringify(name) : "") + " " + attrs.join(" "));
        return;
      }

      if (/^h[1-6]$/.test(tag) || ["p", "li", "label", "th", "td", "blockquote", "code", "pre", "figcaption", "dt", "dd"].includes(tag)) {
        const hasInteractiveChild = el.querySelector && el.querySelector("a,button,input,textarea,select,[role]");
        if (!hasInteractiveChild) {
          const txt = norm(el.innerText || el.textContent || "");
          if (txt && within) {
            const extra = /^h[1-6]$/.test(tag) ? " [level=" + tag[1] + "]" : "";
            lines.push(indent + role + " " + JSON.stringify(txt.slice(0, 140)) + extra);
          } else if (txt && !within) {
            omittedBelow++;
          }
          return;
        }
      }

      if (tag === "iframe") {
        const refId = nextRef++;
        refs.set(refId, el);
        lines.push(indent + "iframe @" + refId + " src=" + JSON.stringify(el.getAttribute("src") || ""));
        try {
          if (el.contentDocument && el.contentDocument.body) {
            visit(el.contentDocument.body, depth + 1);
          }
        } catch {}
        return;
      }

      const nextDepth = ["main", "nav", "form", "section", "article", "dialog", "ul", "ol", "table", "header", "footer"].includes(tag)
        ? depth + 1
        : depth;
      if (el.shadowRoot) {
        for (const child of el.shadowRoot.children) visit(child, nextDepth);
      }
      for (const child of el.children) visit(child, nextDepth);
    };

    visit(rootEl, 1);
    const docHeight = Math.max(document.body?.scrollHeight || 0, document.documentElement?.scrollHeight || 0);
    const remaining = Math.max(0, docHeight - ((window.scrollY || 0) + vh));
    if (scope === "viewport" && (remaining > 40 || omittedBelow > 0)) {
      lines.push("[more content below the viewport: " + Math.round(remaining) + "px remaining; scroll or use scope='full_page']");
    }
    return {
      url: location.href,
      title: document.title,
      refCount: nextRef - 1,
      snapshot: lines.join("\n"),
    };
  };

  window.__meridianDom = {
    version: 2,
    norm,
    isVisible,
    resolve,
    setNativeValue,
    snapshot,
    implicitRole,
    accessibleName,
  };
  return window.__meridianDom;
})();
`;

export function buildSnapshotScript(args: { scope?: string; root?: string; maxNodes?: number } = {}): string {
	return `(() => { ${MERIDIAN_DOM_RUNTIME_JS}; return JSON.stringify(window.__meridianDom.snapshot(${JSON.stringify(args)})); })()`;
}

export function buildElementActionScript(action: string, params: Record<string, any>): string {
	const payload = JSON.stringify({ action, params });
	return `(() => {
  ${MERIDIAN_DOM_RUNTIME_JS}
  const dom = window.__meridianDom;
  const req = ${payload};
  const a = req.action;
  const p = req.params || {};
  const targetSel = p.target ?? p.selector ?? p.ref;

  const dispatchClick = (el, dbl) => {
    el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    const rect = el.getBoundingClientRect();
    const cx = rect.left + rect.width / 2;
    const cy = rect.top + rect.height / 2;
    const opts = { bubbles: true, cancelable: true, view: window, clientX: cx, clientY: cy };
    el.dispatchEvent(new PointerEvent("pointerdown", opts));
    el.dispatchEvent(new MouseEvent("mousedown", opts));
    el.focus?.();
    el.dispatchEvent(new PointerEvent("pointerup", opts));
    el.dispatchEvent(new MouseEvent("mouseup", opts));
    el.click();
    if (dbl) el.dispatchEvent(new MouseEvent("dblclick", opts));
    return { clicked: dom.implicitRole(el), label: dom.accessibleName(el).slice(0, 100) };
  };

  if (a === "click" || a === "dblclick") {
    const el = dom.resolve(targetSel);
    return JSON.stringify(dispatchClick(el, a === "dblclick"));
  }
  if (a === "hover") {
    const el = dom.resolve(targetSel);
    el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    const rect = el.getBoundingClientRect();
    const opts = { bubbles: true, cancelable: true, view: window, clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2 };
    el.dispatchEvent(new PointerEvent("pointerenter", opts));
    el.dispatchEvent(new MouseEvent("mouseenter", opts));
    el.dispatchEvent(new PointerEvent("pointerover", opts));
    el.dispatchEvent(new MouseEvent("mouseover", opts));
    el.dispatchEvent(new MouseEvent("mousemove", opts));
    return JSON.stringify({ hovered: dom.implicitRole(el), label: dom.accessibleName(el).slice(0, 100) });
  }
  if (a === "focus") {
    const el = dom.resolve(targetSel);
    el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    el.focus();
    return JSON.stringify({ focused: dom.implicitRole(el), label: dom.accessibleName(el).slice(0, 100) });
  }
  if (a === "fill" || a === "type") {
    const el = dom.resolve(targetSel);
    el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    el.focus();
    const textVal = String(p.value ?? p.text ?? "");
    const nextVal = a === "type" ? String(el.value ?? el.textContent ?? "") + textVal : textVal;
    dom.setNativeValue(el, nextVal);
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
    if (p.submit) {
      if (el.form) {
        if (typeof el.form.requestSubmit === "function") el.form.requestSubmit();
        else el.form.submit();
      } else {
        el.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", keyCode: 13, bubbles: true, cancelable: true }));
        el.dispatchEvent(new KeyboardEvent("keyup", { key: "Enter", code: "Enter", keyCode: 13, bubbles: true }));
      }
    }
    return JSON.stringify({ action: a, label: dom.accessibleName(el).slice(0, 80), value: String(el.value ?? el.textContent ?? "").slice(0, 120) });
  }
  if (a === "press") {
    const el = targetSel !== undefined && targetSel !== "" ? dom.resolve(targetSel) : (document.activeElement || document.body);
    el.focus?.();
    const rawKey = String(p.key ?? "Enter");
    const parts = rawKey.split("+");
    const key = parts[parts.length - 1];
    const mods = new Set(parts.slice(0, -1).map((m) => m.toLowerCase()));
    const evInit = {
      key,
      code: key.length === 1 ? "Key" + key.toUpperCase() : key,
      keyCode: key === "Enter" ? 13 : key === "Escape" ? 27 : key === "Tab" ? 9 : key === "Backspace" ? 8 : 0,
      ctrlKey: mods.has("control") || mods.has("ctrl"),
      metaKey: mods.has("meta") || mods.has("cmd") || mods.has("command") || mods.has("controlormeta"),
      altKey: mods.has("alt") || mods.has("option"),
      shiftKey: mods.has("shift"),
      bubbles: true,
      cancelable: true,
    };
    const notCancelled = el.dispatchEvent(new KeyboardEvent("keydown", evInit));
    if (key === "Enter" && notCancelled && el.form && (el.tagName || "").toLowerCase() === "input") {
      if (typeof el.form.requestSubmit === "function") el.form.requestSubmit();
      else el.form.submit();
    }
    el.dispatchEvent(new KeyboardEvent("keypress", evInit));
    el.dispatchEvent(new KeyboardEvent("keyup", evInit));
    return JSON.stringify({ pressed: rawKey, target: dom.implicitRole(el) });
  }
  if (a === "select_option") {
    const el = dom.resolve(targetSel);
    if ((el.tagName || "").toLowerCase() !== "select") throw new Error("Target is not a <select> element");
    const wantVal = p.value;
    const wantLabel = p.label;
    const wantIdx = p.index;
    let chosen = null;
    for (let i = 0; i < el.options.length; i++) {
      const opt = el.options[i];
      if (
        (typeof wantIdx === "number" && i === wantIdx) ||
        (wantVal !== undefined && opt.value === String(wantVal)) ||
        (wantLabel !== undefined && dom.norm(opt.text) === dom.norm(wantLabel)) ||
        (wantVal !== undefined && wantLabel === undefined && dom.norm(opt.text) === dom.norm(wantVal))
      ) {
        el.selectedIndex = i;
        opt.selected = true;
        chosen = { index: i, value: opt.value, label: dom.norm(opt.text) };
        break;
      }
    }
    if (!chosen) throw new Error("No matching <option> found");
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
    return JSON.stringify({ selected: chosen });
  }
  if (a === "check" || a === "uncheck") {
    const el = dom.resolve(targetSel);
    const want = a === "check";
    if (Boolean(el.checked) !== want) {
      el.click();
      if (Boolean(el.checked) !== want) {
        el.checked = want;
        el.dispatchEvent(new Event("input", { bubbles: true }));
        el.dispatchEvent(new Event("change", { bubbles: true }));
      }
    }
    return JSON.stringify({ checked: Boolean(el.checked), label: dom.accessibleName(el).slice(0, 80) });
  }
  if (a === "drag_and_drop") {
    const src = dom.resolve(p.source ?? targetSel);
    const dst = dom.resolve(p.destination ?? p.dest ?? p.to);
    src.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    const dt = typeof DataTransfer !== "undefined" ? new DataTransfer() : undefined;
    src.dispatchEvent(new DragEvent("dragstart", { bubbles: true, cancelable: true, dataTransfer: dt }));
    dst.dispatchEvent(new DragEvent("dragenter", { bubbles: true, cancelable: true, dataTransfer: dt }));
    dst.dispatchEvent(new DragEvent("dragover", { bubbles: true, cancelable: true, dataTransfer: dt }));
    dst.dispatchEvent(new DragEvent("drop", { bubbles: true, cancelable: true, dataTransfer: dt }));
    src.dispatchEvent(new DragEvent("dragend", { bubbles: true, cancelable: true, dataTransfer: dt }));
    return JSON.stringify({ dragged: dom.accessibleName(src).slice(0, 60), onto: dom.accessibleName(dst).slice(0, 60) });
  }
  if (a === "scroll") {
    if (targetSel) {
      const el = dom.resolve(targetSel);
      el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
      return JSON.stringify({ scrolledIntoView: dom.accessibleName(el).slice(0, 80), scrollY: Math.round(window.scrollY) });
    }
    if (typeof p.x === "number" || typeof p.y === "number") {
      window.scrollTo(p.x ?? window.scrollX, p.y ?? window.scrollY);
    } else {
      window.scrollBy(p.delta_x ?? 0, p.delta_y ?? 500);
    }
    return JSON.stringify({ scrollX: Math.round(window.scrollX), scrollY: Math.round(window.scrollY), scrollHeight: document.documentElement.scrollHeight });
  }
  if (a === "mouse_click") {
    const x = Number(p.x ?? 0);
    const y = Number(p.y ?? 0);
    const el = document.elementFromPoint(x, y);
    if (!el) throw new Error("No element at coordinates (" + x + ", " + y + ")");
    const opts = { bubbles: true, cancelable: true, view: window, clientX: x, clientY: y };
    el.dispatchEvent(new PointerEvent("pointerdown", opts));
    el.dispatchEvent(new MouseEvent("mousedown", opts));
    el.focus?.();
    el.dispatchEvent(new PointerEvent("pointerup", opts));
    el.dispatchEvent(new MouseEvent("mouseup", opts));
    el.click?.();
    return JSON.stringify({ x, y, target: dom.implicitRole(el), label: dom.accessibleName(el).slice(0, 80) });
  }
  if (a === "text") {
    const root = targetSel ? dom.resolve(targetSel) : (document.body || document.documentElement);
    return JSON.stringify({ url: location.href, title: document.title, text: String(root.innerText || root.textContent || "").slice(0, 24000) });
  }
  if (a === "html") {
    const root = targetSel ? dom.resolve(targetSel) : document.documentElement;
    return JSON.stringify({ url: location.href, html: String(root.outerHTML || "").slice(0, 32000) });
  }
  if (a === "console") {
    const items = Array.isArray(window.__meridianConsole) ? window.__meridianConsole.slice() : [];
    if (p.clear && Array.isArray(window.__meridianConsole)) window.__meridianConsole.length = 0;
    return JSON.stringify({ count: items.length, entries: items });
  }
  throw new Error("Unsupported DOM action: " + a);
})()`;
}

export function buildEvalScript(expression: string, arg?: unknown): string {
	let decodedArg: unknown = arg;
	if (typeof arg === "string") {
		const trimmed = arg.trim();
		if (
			trimmed === "true" ||
			trimmed === "false" ||
			trimmed === "null" ||
			(trimmed.startsWith("{") && trimmed.endsWith("}")) ||
			(trimmed.startsWith("[") && trimmed.endsWith("]")) ||
			/^-?\d+(\.\d+)?$/.test(trimmed)
		) {
			try {
				decodedArg = JSON.parse(trimmed);
			} catch {
				decodedArg = arg;
			}
		}
	}
	const argJson = decodedArg === undefined ? "undefined" : JSON.stringify(decodedArg);
	return `(() => {
  ${MERIDIAN_DOM_RUNTIME_JS}
  const __fnOrVal = (${expression});
  const __out = typeof __fnOrVal === "function" ? __fnOrVal(${argJson}) : __fnOrVal;
  return JSON.stringify(__out === undefined ? null : __out);
})()`;
}

async function ensureLiveMeridianBrowser(
	initialUrl?: string,
	env: Record<string, string | undefined> = process.env,
): Promise<{ ok: boolean; error?: string; state?: any }> {
	const st = await browserHttp("GET", "/state", undefined, env);
	if (!st.ok) return { ok: false, error: st.data?.error || `Browser bridge error (${st.status})` };
	if (st.data?.webview_attached) {
		return { ok: true, state: st.data };
	}
	// Auto-open the built-in Meridian Browser pane via TermEmu's App Bridge so WKWebView attaches live!
	// Forward TERMEMU_AGENT_PANE_ID so TermEmu opens/reuses the Browser inside THIS agent's tab/space.
	const openUrl = initialUrl?.trim() || "about:meridian";
	const paneId = env.TERMEMU_AGENT_PANE_ID?.trim();
	const openBody = paneId ? { url: openUrl, pane_id: paneId } : { url: openUrl };
	const opened = await bridge("POST", "/browser/open", openBody, env);
	if (!opened.ok) {
		return {
			ok: false,
			error:
				opened.data?.error ||
				"Could not auto-open Meridian Browser pane; open the Browser view in TermEmu first",
		};
	}
	const deadline = Date.now() + 3_500;
	while (Date.now() < deadline) {
		await sleep(120);
		const poll = await browserHttp("GET", "/state", undefined, env);
		if (poll.ok && poll.data?.webview_attached) {
			return { ok: true, state: poll.data };
		}
	}
	return {
		ok: false,
		error: "Timed out waiting for Meridian Browser WebView to attach after opening Browser pane",
	};
}

async function waitForLoad(
	timeoutMs = 10_000,
	env: Record<string, string | undefined> = process.env,
): Promise<any> {
	const deadline = Date.now() + Math.min(Math.max(timeoutMs, 300), 30_000);
	// Brief settle window so WebView picks up navigation start before reporting !loading
	await sleep(180);
	let lastState: any = null;
	while (Date.now() < deadline) {
		const st = await browserHttp("GET", "/state", undefined, env);
		if (st.ok) {
			lastState = st.data;
			if (st.data?.webview_attached && st.data.loading === false && st.data.url && st.data.url !== "about:meridian") {
				const ready = await browserHttp(
					"POST",
					"/eval",
					{ script: "JSON.stringify({ readyState: document.readyState, url: location.href, title: document.title })", timeout_ms: 2_000 },
					env,
				);
				if (ready.ok && (ready.data?.result?.readyState === "complete" || ready.data?.result?.readyState === "interactive")) {
					return { ok: true, url: ready.data.result.url, title: ready.data.result.title, readyState: ready.data.result.readyState };
				}
			}
		}
		await sleep(150);
	}
	return { ok: true, timedOut: true, url: lastState?.url, title: lastState?.title };
}

export async function runBrowserAction(
	action: string,
	params: Record<string, any> = {},
	env: Record<string, string | undefined> = process.env,
): Promise<{ ok: boolean; data: any }> {
	if (action === "bookmarks") {
		const res = await bridge("GET", "/browser/bookmarks", undefined, env);
		return { ok: res.ok, data: res.data };
	}
	if (action === "bookmark_add") {
		if (!params.url) return { ok: false, data: { error: "bookmark_add requires url" } };
		const res = await bridge(
			"POST",
			"/browser/bookmark",
			{
				title: params.title || params.url,
				url: params.url,
				folder: params.folder,
				pinned_to_bar: params.pinned_to_bar,
			},
			env,
		);
		return { ok: res.ok, data: res.data };
	}
	if (action === "wait") {
		const ms = Math.min(Math.max(Number(params.ms ?? params.timeout_ms ?? 500), 0), 15_000);
		await sleep(ms);
		return { ok: true, data: { waited_ms: ms } };
	}
	if (action === "state") {
		const st = await browserHttp("GET", "/state", undefined, env);
		return { ok: st.ok, data: st.data };
	}
	if (action === "tabs") {
		const st = await browserHttp("GET", "/tabs", undefined, env);
		return { ok: st.ok, data: st.data };
	}

	if (action === "batch") {
		const steps = Array.isArray(params.steps) ? params.steps : [];
		if (steps.length === 0) return { ok: false, data: { error: "batch requires non-empty steps[]" } };
		const results: any[] = [];
		for (let i = 0; i < steps.length; i++) {
			const step = steps[i] || {};
			const stepAction = String(step.action || "");
			if (!stepAction || stepAction === "batch") {
				return { ok: false, data: { error: `Invalid batch step #${i}: '${stepAction}'`, completed: results } };
			}
			const r = await runBrowserAction(stepAction, step, env);
			results.push({ step: i, action: stepAction, ok: r.ok, data: r.data });
			if (!r.ok) {
				return { ok: false, data: { failed_step: i, action: stepAction, error: r.data?.error || "step failed", results } };
			}
		}
		return { ok: true, data: { steps_completed: results.length, results } };
	}

	// Ensure a live WKWebView host is attached (auto-opening Meridian Browser pane if needed).
	const wantUrl = action === "goto" || action === "open" || action === "new_tab" ? params.url : undefined;
	const ready = await ensureLiveMeridianBrowser(wantUrl, env);
	if (!ready.ok) {
		return { ok: false, data: { error: ready.error } };
	}

	switch (action) {
		case "goto":
		case "open": {
			const url = String(params.url || "").trim();
			if (!url) return { ok: false, data: { error: `${action} requires url` } };
			const nav = await browserHttp("POST", "/navigate", { url }, env);
			if (!nav.ok) return { ok: false, data: nav.data };
			if (params.wait_for_load !== false) {
				const loaded = await waitForLoad(Number(params.timeout_ms ?? 10_000), env);
				return { ok: true, data: { navigated: url, ...loaded } };
			}
			return { ok: true, data: nav.data };
		}
		case "new_tab": {
			const res = await browserHttp("POST", "/new_tab", params.url ? { url: params.url } : {}, env);
			if (res.ok && params.url && params.wait_for_load !== false) {
				const loaded = await waitForLoad(Number(params.timeout_ms ?? 10_000), env);
				return { ok: true, data: { ...res.data, ...loaded } };
			}
			return { ok: res.ok, data: res.data };
		}
		case "select_tab": {
			const res = await browserHttp("POST", "/select_tab", { tab_id: params.tab_id ?? params.id, index: params.index }, env);
			return { ok: res.ok, data: res.data };
		}
		case "close_tab": {
			const res = await browserHttp("POST", "/close_tab", { tab_id: params.tab_id ?? params.id, index: params.index }, env);
			return { ok: res.ok, data: res.data };
		}
		case "back":
		case "forward":
		case "reload": {
			const res = await browserHttp("POST", `/${action}`, {}, env);
			if (res.ok && params.wait_for_load !== false) {
				await waitForLoad(Number(params.timeout_ms ?? 8_000), env);
			}
			return { ok: res.ok, data: res.data };
		}
		case "screenshot": {
			const res = await browserHttp("POST", "/screenshot", params.path ? { path: params.path } : {}, env);
			return { ok: res.ok, data: res.data };
		}
		case "snapshot": {
			const script = buildSnapshotScript({
				scope: params.scope,
				root: params.root ?? params.target,
				maxNodes: params.max_nodes,
			});
			const res = await browserHttp("POST", "/eval", { script, timeout_ms: params.timeout_ms }, env);
			if (!res.ok) return { ok: false, data: res.data };
			return { ok: true, data: res.data?.result ?? res.data };
		}
		case "evaluate": {
			const expr = String(params.expression ?? params.script ?? "").trim();
			if (!expr) return { ok: false, data: { error: "evaluate requires expression or script" } };
			const script = buildEvalScript(expr, params.arg);
			const res = await browserHttp("POST", "/eval", { script, timeout_ms: params.timeout_ms }, env);
			if (!res.ok) return { ok: false, data: res.data };
			return { ok: true, data: { value: res.data?.result, url: res.data?.url, title: res.data?.title } };
		}
		case "fetch": {
			const url = String(params.url || "").trim();
			if (!url) return { ok: false, data: { error: "fetch requires url" } };
			const reqOpts = {
				method: params.method || "GET",
				headers: params.headers,
				body: params.body,
			};
			// Synchronous XHR fallback inside WKWebView evaluateJavaScript so page cookies/origin apply cleanly
			const script = `(() => {
  const xhr = new XMLHttpRequest();
  xhr.open(${JSON.stringify(reqOpts.method)}, ${JSON.stringify(url)}, false);
  const hdrs = ${JSON.stringify(reqOpts.headers || {})};
  for (const [k, v] of Object.entries(hdrs)) xhr.setRequestHeader(k, String(v));
  xhr.send(${reqOpts.body === undefined ? "null" : JSON.stringify(typeof reqOpts.body === "string" ? reqOpts.body : JSON.stringify(reqOpts.body))});
  return JSON.stringify({
    ok: xhr.status >= 200 && xhr.status < 300,
    status: xhr.status,
    statusText: xhr.statusText,
    url: xhr.responseURL,
    body: String(xhr.responseText || "").slice(0, 24000)
  });
})()`;
			const res = await browserHttp("POST", "/eval", { script, timeout_ms: params.timeout_ms ?? 12_000 }, env);
			if (!res.ok) return { ok: false, data: res.data };
			return { ok: true, data: res.data?.result ?? res.data };
		}
		case "wait_for_load": {
			const loaded = await waitForLoad(Number(params.timeout_ms ?? 10_000), env);
			return { ok: true, data: loaded };
		}
		case "wait_for_url": {
			const needle = String(params.url ?? params.pattern ?? "").trim();
			if (!needle) return { ok: false, data: { error: "wait_for_url requires url substring" } };
			const deadline = Date.now() + Math.min(Math.max(Number(params.timeout_ms ?? 10_000), 200), 30_000);
			while (Date.now() < deadline) {
				const st = await browserHttp("GET", "/state", undefined, env);
				const cur = String(st.data?.url || "");
				if (cur.includes(needle)) return { ok: true, data: { matched: true, url: cur, title: st.data?.title } };
				await sleep(150);
			}
			return { ok: false, data: { error: `Timed out waiting for URL containing '${needle}'` } };
		}
		case "wait_for_text": {
			const needle = String(params.text ?? "").trim();
			if (!needle) return { ok: false, data: { error: "wait_for_text requires text" } };
			const deadline = Date.now() + Math.min(Math.max(Number(params.timeout_ms ?? 10_000), 200), 30_000);
			const checkScript = `JSON.stringify({ found: String(document.body?.innerText || "").includes(${JSON.stringify(needle)}), url: location.href })`;
			while (Date.now() < deadline) {
				const res = await browserHttp("POST", "/eval", { script: checkScript, timeout_ms: 2_000 }, env);
				if (res.ok && res.data?.result?.found) return { ok: true, data: { found: true, text: needle, url: res.data.result.url } };
				await sleep(150);
			}
			return { ok: false, data: { error: `Timed out waiting for text '${needle}'` } };
		}
		case "wait_for_selector": {
			const target = params.target ?? params.selector ?? params.ref;
			if (!target) return { ok: false, data: { error: "wait_for_selector requires target selector" } };
			const wantState = String(params.state || "visible");
			const deadline = Date.now() + Math.min(Math.max(Number(params.timeout_ms ?? 10_000), 200), 30_000);
			const checkScript = `(() => {
  ${MERIDIAN_DOM_RUNTIME_JS}
  try {
    const el = window.__meridianDom.resolve(${JSON.stringify(target)});
    const vis = window.__meridianDom.isVisible(el);
    return JSON.stringify({ present: true, visible: vis });
  } catch {
    return JSON.stringify({ present: false, visible: false });
  }
})()`;
			while (Date.now() < deadline) {
				const res = await browserHttp("POST", "/eval", { script: checkScript, timeout_ms: 2_000 }, env);
				const r = res.data?.result;
				if (res.ok && r) {
					const ok =
						wantState === "hidden"
							? !r.visible
							: wantState === "attached"
								? r.present
								: r.visible;
					if (ok) return { ok: true, data: { matched: true, target, state: wantState } };
				}
				await sleep(150);
			}
			return { ok: false, data: { error: `Timed out waiting for selector '${target}' to be ${wantState}` } };
		}
		case "wait_for_function": {
			const expr = String(params.expression ?? params.script ?? "").trim();
			if (!expr) return { ok: false, data: { error: "wait_for_function requires expression" } };
			const deadline = Date.now() + Math.min(Math.max(Number(params.timeout_ms ?? 10_000), 200), 30_000);
			const checkScript = `(() => { const f = (${expr}); const v = typeof f === "function" ? f() : f; return JSON.stringify({ truthy: Boolean(v) }); })()`;
			while (Date.now() < deadline) {
				const res = await browserHttp("POST", "/eval", { script: checkScript, timeout_ms: 2_000 }, env);
				if (res.ok && res.data?.result?.truthy) return { ok: true, data: { matched: true } };
				await sleep(150);
			}
			return { ok: false, data: { error: "Timed out waiting for predicate function to become truthy" } };
		}
		case "click":
		case "dblclick":
		case "hover":
		case "fill":
		case "type":
		case "press":
		case "select_option":
		case "check":
		case "uncheck":
		case "focus":
		case "drag_and_drop":
		case "scroll":
		case "mouse_click":
		case "text":
		case "html":
		case "console": {
			const script = buildElementActionScript(action, params);
			const res = await browserHttp("POST", "/eval", { script, timeout_ms: params.timeout_ms }, env);
			if (!res.ok) return { ok: false, data: res.data };
			return { ok: true, data: res.data?.result ?? res.data };
		}
		default:
			return { ok: false, data: { error: `Unknown browser action '${action}'` } };
	}
}

export default function (pi: any) {
	announce(pi, "emu-browser");

	pi.registerTool({
		name: "browser",
		label: "Meridian Browser",
		description:
			"Control TermEmu's built-in Meridian Browser. ALWAYS prefer this tool over external browsers (ego-browser, Playwright, Chrome, open) unless the user explicitly asks for an external browser. " +
			"Auto-opens the Meridian Browser pane when not open yet. " +
			"Actions: goto/open, snapshot (viewport|full_page|subtree returning @N refs), screenshot (PNG path), click, dblclick, hover, fill, type, press, select_option, check, uncheck, focus, drag_and_drop, scroll, mouse_click, evaluate, fetch, text, html, console, wait_for_selector, wait_for_text, wait_for_url, wait_for_function, wait_for_load, wait, back, forward, reload, tabs, new_tab, select_tab, close_tab, bookmarks, bookmark_add, and batch (run multiple steps in one round). " +
			"Selectors accept @N / ref=N from snapshot, text=..., role=button[name='...'], css=..., xpath=..., :has-text('...'), and >> nth=N.",
		parameters: {
			type: "object",
			properties: {
				action: {
					type: "string",
					enum: [...BROWSER_ACTIONS],
					description: "Browser action to execute",
				},
				url: { type: "string", description: "Target URL for goto, open, new_tab, fetch, wait_for_url, or bookmark_add" },
				target: {
					type: "string",
					description: "Element target: @N ref from snapshot, text=..., role=button[name='...'], css=..., xpath=..., or raw CSS selector",
				},
				value: { type: "string", description: "Value/text for fill, type, or select_option" },
				text: { type: "string", description: "Text for type, fill, or wait_for_text" },
				key: { type: "string", description: "Key or chord for press (e.g. Enter, Escape, Tab, Meta+a)" },
				label: { type: "string", description: "Option visible label for select_option" },
				index: { type: "number", description: "Zero-based index for select_tab, close_tab, or select_option" },
				tab_id: { type: "string", description: "Tab UUID or p1/p2 label for select_tab or close_tab" },
				source: { type: "string", description: "Source selector for drag_and_drop" },
				destination: { type: "string", description: "Destination selector for drag_and_drop" },
				scope: { type: "string", enum: ["viewport", "full_page", "subtree"], description: "Snapshot scope (default: viewport)" },
				root: { type: "string", description: "Root @ref or selector when scope='subtree'" },
				path: { type: "string", description: "Absolute file path for screenshot PNG (optional; defaults to temp PNG)" },
				expression: { type: "string", description: "JavaScript expression or function for evaluate or wait_for_function" },
				arg: {
					type: "string",
					description: "Optional argument (JSON-serialized value or plain string) passed to evaluate function",
				},
				state: { type: "string", enum: ["visible", "attached", "hidden"], description: "Desired element state for wait_for_selector" },
				submit: { type: "boolean", description: "Submit parent form / press Enter after fill or type" },
				x: { type: "number", description: "X coordinate in CSS pixels for mouse_click or scroll" },
				y: { type: "number", description: "Y coordinate in CSS pixels for mouse_click or scroll" },
				delta_x: { type: "number", description: "Horizontal scroll delta in pixels" },
				delta_y: { type: "number", description: "Vertical scroll delta in pixels" },
				timeout_ms: { type: "number", description: "Timeout in milliseconds for waits or evaluate" },
				wait_for_load: { type: "boolean", description: "Whether goto/open/reload waits for load (default: true)" },
				clear: { type: "boolean", description: "Clear console buffer after reading console entries" },
				steps: {
					type: "array",
					description: "Ordered list of browser step objects for action='batch'",
					items: { type: "object", additionalProperties: true },
				},
			},
			required: ["action"],
		},
		async execute(_id: string, params: any) {
			const settings = loadEmuSettings(process.env);
			if (!settings.tools.browser) {
				return text("Browser tool is disabled in Emu Settings (Tools -> Browser).", { ok: false, disabled: true });
			}
			const res = await runBrowserAction(params.action, params);
			if (params.action === "snapshot" && res.ok && typeof res.data?.snapshot === "string") {
				return text(res.data.snapshot, res.data);
			}
			const formatted = JSON.stringify(res.data ?? null, null, 2);
			return text(res.ok ? formatted : `Browser error: ${formatted}`, { ok: res.ok, ...res.data });
		},
	});

	pi.registerCommand?.("browser", {
		description: "Show TermEmu Meridian Browser connection status and active tab",
		handler: async (_args: string, ctx: any) => {
			const st = await browserHttp("GET", "/state");
			if (!st.ok) {
				ctx.ui.notify(`Meridian Browser bridge unavailable: ${st.data?.error ?? st.status}`, "warning");
				return;
			}
			const tabs = Array.isArray(st.data?.tabs) ? st.data.tabs.length : st.data?.tab_count ?? 0;
			ctx.ui.notify(
				`Meridian Browser (${st.data?.webview_attached ? "live" : "not open yet"}): ${st.data?.title || "Start"} — ${st.data?.url || "about:meridian"} (${tabs} tab${tabs === 1 ? "" : "s"})`,
				"info",
			);
		},
	});
}
