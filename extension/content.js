/* global UniRecorderSelector */
(function () {
  function linuxChrome() {
    return navigator.userAgent.includes("Linux") && !navigator.userAgent.includes("Android");
  }

  function viewportOrigin() {
    const side = Math.max(0, (window.outerWidth - window.innerWidth) / 2);
    const horizontalChrome = Math.max(0, window.outerWidth - window.innerWidth);
    const verticalChrome = Math.max(0, window.outerHeight - window.innerHeight);
    let chromeY = verticalChrome;
    // On this Linux Chrome, outerHeight includes a bottom frame about as tall as
    // both side borders. Treating the whole difference as toolbar puts the page too low.
    if (linuxChrome() && horizontalChrome > 0 && verticalChrome - horizontalChrome > side) {
      chromeY = verticalChrome - horizontalChrome;
    }
    return {
      x: window.screenX + side,
      y: window.screenY + chromeY,
      dpr: window.devicePixelRatio || 1,
    };
  }

  function toClient(screenX, screenY, origin) {
    const dpr = origin.dpr || 1;
    // Linux and Windows pointer hooks report device pixels. DOM coordinates are CSS pixels.
    const devicePixels = linuxChrome() || navigator.userAgent.includes("Windows");
    const cssX = devicePixels ? screenX / dpr : screenX;
    const cssY = devicePixels ? screenY / dpr : screenY;
    return { x: cssX - origin.x, y: cssY - origin.y, dpr };
  }

  function screenBounds(node, origin) {
    if (!node || !node.getBoundingClientRect) return null;
    const r = node.getBoundingClientRect();
    const dpr = origin.dpr || 1;
    const devicePixels = linuxChrome() || navigator.userAgent.includes("Windows");
    const mul = devicePixels ? dpr : 1;
    const width = Math.round(r.width * mul);
    const height = Math.round(r.height * mul);
    if (width < 1 || height < 1) return null;
    return {
      x: Math.round((origin.x + r.left) * mul),
      y: Math.round((origin.y + r.top) * mul),
      width,
      height,
    };
  }

  function deepElementFromPoint(x, y) {
    let node = document.elementFromPoint(x, y);
    const hosts = [];
    let closed = false;
    while (node && node.shadowRoot) {
      const inner = node.shadowRoot.elementFromPoint(x, y);
      if (!inner || inner === node) break;
      hosts.push(node);
      node = inner;
    }
    // A closed shadow root cannot be pierced, and the page does not expose it.
    // The selector then names the host that elementFromPoint returned.
    return { node, hosts, closed };
  }

  function sameSrcIndex(iframe) {
    const src = iframe.getAttribute("src") || iframe.src || "";
    const frames = Array.from(document.querySelectorAll("iframe, frame"));
    let index = 0;
    for (const frame of frames) {
      if (frame === iframe) return index;
      const other = frame.getAttribute("src") || frame.src || "";
      if (sameDocument(other, src)) index += 1;
    }
    return index;
  }

  function sameDocument(left, right) {
    try {
      const a = new URL(left, location.href);
      const b = new URL(right, location.href);
      return a.origin === b.origin && a.pathname === b.pathname;
    } catch (_err) {
      return left === right;
    }
  }

  function frameContentOrigin(iframe, parentOrigin) {
    const rect = iframe.getBoundingClientRect();
    const style = getComputedStyle(iframe);
    const left = rect.left + parseFloat(style.borderLeftWidth || "0") + parseFloat(style.paddingLeft || "0");
    const top = rect.top + parseFloat(style.borderTopWidth || "0") + parseFloat(style.paddingTop || "0");
    return {
      x: parentOrigin.x + left,
      y: parentOrigin.y + top,
      dpr: parentOrigin.dpr,
      width: iframe.clientWidth,
      height: iframe.clientHeight,
    };
  }

  function describe(node) {
    if (!node || node.nodeType !== 1) return {};
    return {
      html_id: node.id || null,
      html_tag: node.tagName ? node.tagName.toLowerCase() : null,
      html_class: node.getAttribute("class") || null,
    };
  }

  function probe(message) {
    const origin = message.origin || viewportOrigin();
    const client = toClient(message.x, message.y, origin);
    const hit = deepElementFromPoint(client.x, client.y);
    if (!hit.node) {
      return { ok: false, reason: "no element at point", origin };
    }
    const shadowPath = hit.hosts.map((host) => UniRecorderSelector.buildSelector(host).selector).filter(Boolean);
    const tag = hit.node.tagName ? hit.node.tagName.toLowerCase() : "";
    if (tag === "iframe" || tag === "frame") {
      const built = UniRecorderSelector.buildSelector(hit.node);
      const archived = UniRecorderSelector.absoluteXPath(hit.node);
      return {
        ok: true,
        kind: "frame",
        iframe_selector: built.selector,
        iframe_selector_kind: built.kind,
        iframe_unique: built.unique,
        iframe_xpath: archived.xpath,
        iframe_xpath_limitation: archived.limitation,
        iframe_html_id: hit.node.id || null,
        iframe_src: hit.node.getAttribute("src") || hit.node.src || null,
        iframe_index: sameSrcIndex(hit.node),
        content_origin: frameContentOrigin(hit.node, origin),
        bounds: screenBounds(hit.node, origin),
        shadow_path: shadowPath,
        origin,
        url: location.href,
        ...describe(hit.node),
      };
    }
    const built = UniRecorderSelector.buildSelector(hit.node);
    const archived = UniRecorderSelector.absoluteXPath(hit.node);
    return {
      ok: true,
      kind: "element",
      selector: built.selector,
      selector_kind: built.kind,
      unique: built.unique,
      xpath: archived.xpath,
      xpath_limitation: archived.limitation,
      shadow_path: shadowPath,
      closed_shadow: hit.closed,
      bounds: screenBounds(hit.node, origin),
      origin,
      url: location.href,
      ...describe(hit.node),
    };
  }

  function query(message) {
    let root = document;
    for (const hostSelector of message.shadow_path || []) {
      const hosts = UniRecorderSelector.querySelectorIn(root, hostSelector, hostSelector.startsWith("//") ? "xpath" : "css");
      if (hosts.length !== 1 || !hosts[0].shadowRoot) {
        return { ok: false, count: hosts.length, reason: "shadow host was not found or is closed" };
      }
      root = hosts[0].shadowRoot;
    }
    const nodes = UniRecorderSelector.querySelectorIn(root, message.selector, message.selector_kind);
    const node = nodes.length === 1 ? nodes[0] : null;
    return {
      ok: nodes.length === 1,
      count: nodes.length,
      html_id: node && node.id ? node.id : null,
      html_tag: node && node.tagName ? node.tagName.toLowerCase() : null,
      text: node ? (node.innerText || node.value || "").slice(0, 80) : null,
    };
  }

  function findFrame(message) {
    const nodes = UniRecorderSelector.querySelectorIn(
      document,
      message.selector,
      message.selector_kind || (message.selector && message.selector.startsWith("//") ? "xpath" : "css")
    );
    if (nodes.length !== 1) return { ok: false, count: nodes.length };
    const node = nodes[0];
    return {
      ok: true,
      count: 1,
      src: node.getAttribute("src") || node.src || null,
      html_id: node.id || null,
      index: sameSrcIndex(node),
    };
  }

  chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
    if (!message || !message.op) return undefined;
    if (message.op === "probe") {
      sendResponse(probe(message));
      return true;
    }
    if (message.op === "query") {
      sendResponse(query(message));
      return true;
    }
    if (message.op === "find-frame") {
      sendResponse(findFrame(message));
      return true;
    }
    if (message.op === "origin") {
      sendResponse({ ok: true, origin: viewportOrigin(), url: location.href });
      return true;
    }
    return undefined;
  });
})();
