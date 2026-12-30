const HOST = "com.uni_recorder.bridge";

let port = null;

function connect() {
  if (port) return;
  try {
    port = chrome.runtime.connectNative(HOST);
  } catch (_err) {
    port = null;
    setTimeout(connect, 1500);
    return;
  }
  port.onMessage.addListener((message) => {
    handle(message).then((reply) => {
      if (port) port.postMessage(reply);
    }).catch((err) => {
      if (port) port.postMessage({ id: message && message.id, ok: false, error: String(err) });
    });
  });
  port.onDisconnect.addListener(() => {
    port = null;
    setTimeout(connect, 1500);
  });
}

function originOf(url) {
  try {
    return new URL(url).origin;
  } catch (_err) {
    return null;
  }
}

async function framesOf(tabId) {
  return chrome.webNavigation.getAllFrames({ tabId });
}

async function send(tabId, frameId, message) {
  try {
    return await chrome.tabs.sendMessage(tabId, message, { frameId });
  } catch (err) {
    return { ok: false, reason: String(err) };
  }
}

async function tabForPoint(x, y) {
  const windows = await chrome.windows.getAll({ populate: true, windowTypes: ["normal"] });
  const containing = windows.filter((win) => {
    if (win.left == null || win.top == null || win.width == null || win.height == null) return false;
    return x >= win.left && y >= win.top && x < win.left + win.width && y < win.top + win.height;
  });
  const win = containing.find((item) => item.focused) || containing[0];
  if (!win) return null;
  const tab = (win.tabs || []).find((item) => item.active);
  return tab || null;
}

function sameDocument(frameUrl, iframeSrc) {
  try {
    const frame = new URL(frameUrl);
    const src = new URL(iframeSrc, frameUrl);
    return frame.origin === src.origin && frame.pathname === src.pathname;
  } catch (_err) {
    return frameUrl === iframeSrc;
  }
}

async function childFrame(tabId, parentFrameId, iframeSrc, iframeIndex) {
  const frames = await framesOf(tabId);
  const children = (frames || []).filter((frame) => frame.parentFrameId === parentFrameId);
  if (!children.length) return null;
  const described = [];
  for (const child of children) {
    const info = await send(tabId, child.frameId, { op: "origin" });
    described.push({
      child,
      url: (info && info.url) || child.url || "",
    });
  }
  const matched = iframeSrc
    ? described.filter((item) => item.url && sameDocument(item.url, iframeSrc))
    : [];
  const pool = matched.length ? matched : described;
  if (pool.length === 1) return pool[0].child;
  if (typeof iframeIndex === "number" && iframeIndex >= 0 && iframeIndex < pool.length) {
    // Several frames can share a URL. Pair them by document order when the counts agree,
    // otherwise fall back to frame id order and let resolve re-check the iframe selector.
    const ordered = pool.slice().sort((a, b) => a.child.frameId - b.child.frameId);
    return ordered[iframeIndex].child;
  }
  return pool[0].child;
}

function hopStatus(ok, limitation) {
  return {
    status: ok ? "resolved" : "partial",
    limitation: ok ? null : limitation,
  };
}

async function hit(message) {
  const tab = await tabForPoint(message.x, message.y);
  if (!tab) {
    return { id: message.id, ok: false, error: "point is not over a Chromium window" };
  }
  const chain = [{
    url: tab.url || null,
    origin: originOf(tab.url || ""),
    iframe_selector: null,
    iframe_xpath: null,
    iframe_xpath_limitation: null,
    iframe_html_id: null,
    cross_origin: false,
    status: "resolved",
    limitation: null,
  }];
  let frameId = 0;
  let parentUrl = tab.url || null;
  let origin = null;
  let last = null;
  for (let depth = 0; depth < 12; depth += 1) {
    const probe = await send(tab.id, frameId, {
      op: "probe",
      x: message.x,
      y: message.y,
      origin,
    });
    if (!probe || !probe.ok) {
      return {
        id: message.id,
        ok: true,
        dom: {
          status: chain.length > 1 ? "partial" : "unavailable",
          page_url: tab.url || null,
          frame_chain: chain,
          selector: null,
          selector_kind: null,
          xpath: null,
          xpath_limitation: (probe && probe.reason) || "frame did not answer the hit test",
          shadow_path: [],
          html_id: null,
          html_tag: null,
          html_class: null,
          limitation: (probe && probe.reason) || "frame did not answer the hit test",
        },
      };
    }
    if (probe.url && depth === 0) {
      chain[0].url = probe.url;
      chain[0].origin = originOf(probe.url);
      parentUrl = probe.url;
    }
    if (probe.kind !== "frame") {
      last = probe;
      break;
    }
    const child = await childFrame(tab.id, frameId, probe.iframe_src, probe.iframe_index);
    const childUrl = child ? child.url : probe.iframe_src;
    const parentOrigin = originOf(parentUrl || "");
    const childOrigin = originOf(childUrl || "");
    const cross = Boolean(parentOrigin && childOrigin && parentOrigin !== childOrigin);
    const unique = Boolean(child && probe.iframe_unique);
    const hop = hopStatus(
      unique,
      child ? "iframe selector was not unique" : "child frame was not reachable"
    );
    chain.push({
      url: childUrl || null,
      origin: childOrigin,
      iframe_selector: probe.iframe_selector || null,
      iframe_xpath: probe.iframe_xpath || null,
      iframe_xpath_limitation: probe.iframe_xpath ? null : (probe.iframe_xpath_limitation || "absolute XPath could not be built"),
      iframe_html_id: probe.iframe_html_id || null,
      cross_origin: cross,
      status: hop.status,
      limitation: hop.limitation,
    });
    if (!child) {
      return {
        id: message.id,
        ok: true,
        dom: {
          status: "partial",
          page_url: chain[0].url || tab.url || null,
          frame_chain: chain,
          selector: null,
          selector_kind: null,
          xpath: null,
          xpath_limitation: "cross-origin or nested frame could not be resolved",
          shadow_path: probe.shadow_path || [],
          html_id: probe.html_id || null,
          html_tag: probe.html_tag || null,
          html_class: probe.html_class || null,
          limitation: "cross-origin or nested frame could not be resolved",
        },
      };
    }
    parentUrl = child.url || parentUrl;
    frameId = child.frameId;
    origin = probe.content_origin;
  }
  if (!last) {
    return { id: message.id, ok: false, error: "frame chain was too deep" };
  }
  const framesResolved = chain.every((hop) => hop.status === "resolved");
  const status = last.unique && framesResolved && !last.closed_shadow ? "resolved" : "partial";
  let limitation = null;
  if (last.closed_shadow) {
    limitation = "closed shadow root hid the inner node; selector names the host";
  } else if (!last.unique) {
    limitation = "selector was not unique in the owning document";
  } else if (!framesResolved) {
    limitation = "selector or frame chain is only partly unique";
  }
  return {
    id: message.id,
    ok: true,
    dom: {
      status,
      page_url: chain[0].url || tab.url || null,
      frame_chain: chain,
      selector: last.selector,
      selector_kind: last.selector_kind,
      xpath: last.xpath || null,
      xpath_limitation: last.xpath ? null : (last.xpath_limitation || "absolute XPath could not be built"),
      shadow_path: last.shadow_path || [],
      html_id: last.html_id || null,
      html_tag: last.html_tag || null,
      html_class: last.html_class || null,
      limitation,
    },
  };
}

async function tabForResolve(pageUrl) {
  if (pageUrl) {
    const tabs = await chrome.tabs.query({});
    const exact = tabs.find((tab) => tab.url === pageUrl);
    if (exact) return exact;
    const same = tabs.find((tab) => tab.url && sameDocument(tab.url, pageUrl));
    if (same) return same;
  }
  const tabs = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
  return tabs[0] || null;
}

async function resolve(message) {
  const tab = await tabForResolve(message.page_url);
  if (!tab) return { id: message.id, ok: false, error: "no matching tab" };
  const chain = message.frame_chain || [];
  let frameId = 0;
  for (let i = 1; i < chain.length; i += 1) {
    const hop = chain[i];
    const found = await send(tab.id, frameId, {
      op: "find-frame",
      selector: hop.iframe_selector,
      selector_kind: hop.iframe_selector && hop.iframe_selector.startsWith("//") ? "xpath" : "css",
    });
    if (!found || !found.ok) {
      return { id: message.id, ok: false, error: "iframe selector did not match after reload", hop: i };
    }
    const child = await childFrame(tab.id, frameId, found.src || hop.url, found.index);
    if (!child) {
      return { id: message.id, ok: false, error: "child frame missing after reload", hop: i };
    }
    frameId = child.frameId;
  }
  const result = await send(tab.id, frameId, {
    op: "query",
    selector: message.selector,
    selector_kind: message.selector_kind,
    shadow_path: message.shadow_path || [],
  });
  return {
    id: message.id,
    ok: Boolean(result && result.ok),
    frame_id: frameId,
    result,
  };
}

async function handle(message) {
  if (!message || !message.op) return { ok: false, error: "missing op" };
  if (message.op === "hit") return hit(message);
  if (message.op === "resolve") return resolve(message);
  if (message.op === "ping") return { id: message.id, ok: true };
  return { id: message.id, ok: false, error: "unknown op" };
}

connect();
chrome.runtime.onStartup.addListener(connect);
chrome.runtime.onInstalled.addListener(connect);
