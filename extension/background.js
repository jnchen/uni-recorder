const HOST = "com.uni_recorder.bridge";

let port = null;
let reconnectTimer = null;
const dprByWindow = new Map();

function replyWith(message, body) {
  const id = message && message.id;
  const reqId = message && (message.req_id != null ? message.req_id : message.id);
  return Object.assign({ id, req_id: reqId }, body);
}

function scheduleReconnect() {
  if (reconnectTimer !== null) return;
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    connect();
  }, 1000);
}

function connect() {
  if (port) return;
  let currentPort;
  try {
    currentPort = chrome.runtime.connectNative(HOST);
  } catch (_err) {
    port = null;
    scheduleReconnect();
    return;
  }
  port = currentPort;
  currentPort.onMessage.addListener((message) => {
    handle(message).then((reply) => {
      if (port !== currentPort) return;
      try {
        currentPort.postMessage(reply);
      } catch (_err) {
        if (port === currentPort) {
          port = null;
          scheduleReconnect();
        }
      }
    }).catch((err) => {
      if (port !== currentPort) return;
      try {
        currentPort.postMessage(replyWith(message, { ok: false, error: String(err) }));
      } catch (_err) {
        if (port === currentPort) {
          port = null;
          scheduleReconnect();
        }
      }
    });
  });
  currentPort.onDisconnect.addListener(() => {
    if (port === currentPort) {
      port = null;
    }
    scheduleReconnect();
  });
}

function originOf(url) {
  try {
    return new URL(url).origin;
  } catch (_err) {
    return null;
  }
}

function isInjectableUrl(url) {
  if (!url) return false;
  return /^(https?|file|ftp):/i.test(url);
}

async function framesOf(tabId) {
  try {
    return await chrome.webNavigation.getAllFrames({ tabId });
  } catch (_err) {
    return [];
  }
}

async function send(tabId, frameId, message, timeoutMs = 400) {
  let timer = null;
  try {
    return await Promise.race([
      chrome.tabs.sendMessage(tabId, message, { frameId }),
      new Promise((resolve) => {
        timer = setTimeout(
          () => resolve({ ok: false, reason: "frame did not answer the hit test" }),
          timeoutMs
        );
      }),
    ]);
  } catch (err) {
    return { ok: false, reason: String(err) };
  } finally {
    if (timer !== null) clearTimeout(timer);
  }
}

function devicePixelInput() {
  return navigator.userAgent.includes("Windows")
    || (navigator.userAgent.includes("Linux") && !navigator.userAgent.includes("Android"));
}

function toCssPoint(x, y, dpr) {
  if (!devicePixelInput() || !dpr) return { x, y };
  return { x: x / dpr, y: y / dpr };
}

function pointInWindow(win, x, y, dpr) {
  const css = toCssPoint(x, y, dpr);
  return (
    css.x >= win.left
    && css.y >= win.top
    && css.x < win.left + win.width
    && css.y < win.top + win.height
  );
}

async function tabForPoint(x, y, timeoutMs) {
  const windows = await chrome.windows.getAll({ populate: true, windowTypes: ["normal"] });
  const candidates = windows
    .filter((win) =>
      win.state !== "minimized"
      && win.left != null
      && win.top != null
      && win.width != null
      && win.height != null
    )
    .sort((a, b) => Number(Boolean(b.focused)) - Number(Boolean(a.focused)));

  const originTimeout = Math.max(80, Math.min(180, Math.floor(timeoutMs / 2)));

  // Fast path: check focused window first using cached DPR when available.
  const focused = candidates.find((win) => win.focused);
  if (focused) {
    const tab = (focused.tabs || []).find((item) => item.active);
    if (tab && isInjectableUrl(tab.url)) {
      const cachedDpr = dprByWindow.get(focused.id);
      if (cachedDpr && pointInWindow(focused, x, y, cachedDpr)) {
        return tab;
      }
      const info = await send(tab.id, 0, { op: "origin" }, originTimeout);
      const dpr = (info && info.origin && info.origin.dpr) || cachedDpr || 1;
      if (info && info.origin && info.origin.dpr) {
        dprByWindow.set(focused.id, info.origin.dpr);
      }
      if (pointInWindow(focused, x, y, dpr)) {
        return tab;
      }
    }
  }

  // Fallback: check remaining windows in parallel so a single unresponsive tab
  // never stalls the entire hit test sequentially.
  const others = candidates.filter((win) => win !== focused);
  const checked = await Promise.all(
    others.map(async (win) => {
      const tab = (win.tabs || []).find((item) => item.active);
      if (!tab || !isInjectableUrl(tab.url)) return null;
      let dpr = dprByWindow.get(win.id);
      if (!dpr) {
        const info = await send(tab.id, 0, { op: "origin" }, originTimeout);
        dpr = (info && info.origin && info.origin.dpr) || 1;
        if (info && info.origin && info.origin.dpr) {
          dprByWindow.set(win.id, info.origin.dpr);
        }
      }
      return pointInWindow(win, x, y, dpr) ? tab : null;
    })
  );
  return checked.find(Boolean) || null;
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

async function childFrame(tabId, parentFrameId, iframeSrc, iframeIndex, timeoutMs = 200) {
  const frames = await framesOf(tabId);
  const children = (frames || []).filter((frame) => frame.parentFrameId === parentFrameId);
  if (!children.length) return null;

  // Match directly against webNavigation frame URLs first to avoid messaging
  // hidden, sandboxed, or cross-origin frames that may never answer.
  let described = children.map((child) => ({
    child,
    url: child.url || "",
  }));
  let matched = iframeSrc
    ? described.filter((item) => item.url && sameDocument(item.url, iframeSrc))
    : [];

  if (!matched.length && iframeSrc) {
    const needsProbe = described.filter((item) => !item.url || item.url === "about:blank");
    if (needsProbe.length) {
      const probeTimeout = Math.max(80, Math.min(180, timeoutMs));
      const probed = await Promise.all(
        needsProbe.map(async (item) => {
          const info = await send(tabId, item.child.frameId, { op: "origin" }, probeTimeout);
          return {
            child: item.child,
            url: (info && info.url) || item.url || "",
          };
        })
      );
      const byId = new Map(probed.map((item) => [item.child.frameId, item.url]));
      described = described.map((item) => ({
        child: item.child,
        url: byId.get(item.child.frameId) || item.url,
      }));
      matched = described.filter((item) => item.url && sameDocument(item.url, iframeSrc));
    }
  }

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
  const isHover = Boolean(message.hover);
  const rawBudget = Number(message.timeout_ms) || (isHover ? 300 : 1200);
  const budget = Math.max(120, Math.min(rawBudget, isHover ? 320 : 1200));
  const started = Date.now();
  const remaining = () => Math.max(60, budget - (Date.now() - started));

  const tab = await tabForPoint(message.x, message.y, remaining());
  if (!tab) {
    return replyWith(message, { ok: false, error: "point is not over a Chromium window" });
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
    const probe = await send(
      tab.id,
      frameId,
      {
        op: "probe",
        x: message.x,
        y: message.y,
        origin,
      },
      remaining()
    );
    if (!probe || !probe.ok) {
      return replyWith(message, {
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
      });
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
    const child = await childFrame(
      tab.id,
      frameId,
      probe.iframe_src,
      probe.iframe_index,
      remaining()
    );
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
      return replyWith(message, {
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
      });
    }
    parentUrl = child.url || parentUrl;
    frameId = child.frameId;
    origin = probe.content_origin;
  }
  if (!last) {
    return replyWith(message, { ok: false, error: "frame chain was too deep" });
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
  return replyWith(message, {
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
      bounds: last.bounds || null,
    },
  });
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
  if (!tab) return replyWith(message, { ok: false, error: "no matching tab" });
  const chain = message.frame_chain || [];
  let frameId = 0;
  for (let i = 1; i < chain.length; i += 1) {
    const hop = chain[i];
    const found = await send(tab.id, frameId, {
      op: "find-frame",
      selector: hop.iframe_selector,
      selector_kind: hop.iframe_selector && hop.iframe_selector.startsWith("//") ? "xpath" : "css",
    }, 1000);
    if (!found || !found.ok) {
      return replyWith(message, { ok: false, error: "iframe selector did not match after reload", hop: i });
    }
    const child = await childFrame(tab.id, frameId, found.src || hop.url, found.index, 400);
    if (!child) {
      return replyWith(message, { ok: false, error: "child frame missing after reload", hop: i });
    }
    frameId = child.frameId;
  }
  const result = await send(tab.id, frameId, {
    op: "query",
    selector: message.selector,
    selector_kind: message.selector_kind,
    shadow_path: message.shadow_path || [],
  }, 1000);
  return replyWith(message, {
    ok: Boolean(result && result.ok),
    frame_id: frameId,
    result,
  });
}

async function handle(message) {
  if (!message || !message.op) return replyWith(message, { ok: false, error: "missing op" });
  if (message.op === "hit") return hit(message);
  if (message.op === "resolve") return resolve(message);
  if (message.op === "ping") return replyWith(message, { ok: true });
  return replyWith(message, { ok: false, error: "unknown op" });
}

connect();
chrome.runtime.onStartup.addListener(connect);
chrome.runtime.onInstalled.addListener(connect);
