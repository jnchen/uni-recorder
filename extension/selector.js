/* global CSS */
(function (root) {
  const STABLE_ATTRS = [
    "data-testid",
    "data-test",
    "data-qa",
    "data-cy",
    "name",
    "aria-label",
    "placeholder",
  ];

  function isStableId(id) {
    if (!id || id.length > 80) return false;
    if (/^[0-9]/.test(id)) return false;
    if (/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(id)) return false;
    if (/^:r[0-9a-z]+:$/i.test(id)) return false;
    if (/^(ember|react|mui|radix|headlessui|aria)[-_:]/i.test(id)) return false;
    if (/[0-9]{6,}/.test(id)) return false;
    return /^[A-Za-z][\w:.-]*$/.test(id);
  }

  function scopeOf(node) {
    const rootNode = node.getRootNode();
    return rootNode.querySelectorAll ? rootNode : node.ownerDocument;
  }

  function uniqueCss(node, selector) {
    try {
      const found = scopeOf(node).querySelectorAll(selector);
      return found.length === 1 && found[0] === node;
    } catch (_err) {
      return false;
    }
  }

  function attrSelector(node, attr, value) {
    const tag = node.tagName.toLowerCase();
    return `${tag}[${attr}=${JSON.stringify(value)}]`;
  }

  function stableAnchorSelector(node) {
    if (node.id && isStableId(node.id)) {
      const selector = `#${CSS.escape(node.id)}`;
      if (uniqueCss(node, selector)) return selector;
    }
    for (const attr of STABLE_ATTRS) {
      const value = node.getAttribute && node.getAttribute(attr);
      if (!value || value.length > 120) continue;
      const selector = attrSelector(node, attr, value);
      if (uniqueCss(node, selector)) return selector;
    }
    return null;
  }

  function nthOfType(node) {
    const parent = node.parentElement;
    if (!parent) return 1;
    const tag = node.tagName;
    let index = 0;
    for (const child of parent.children) {
      if (child.tagName === tag) index += 1;
      if (child === node) return index;
    }
    return 1;
  }

  function sameTagCount(node) {
    const parent = node.parentElement;
    if (!parent) return 1;
    let count = 0;
    for (const child of parent.children) {
      if (child.tagName === node.tagName) count += 1;
    }
    return count;
  }

  function relativeFrom(anchor, node) {
    const parts = [];
    let current = node;
    while (current && current !== anchor) {
      const tag = current.tagName.toLowerCase();
      const piece = sameTagCount(current) > 1 ? `${tag}:nth-of-type(${nthOfType(current)})` : tag;
      parts.unshift(piece);
      current = current.parentElement;
    }
    if (current !== anchor) return null;
    const prefix = anchor && anchor !== node.ownerDocument.documentElement && anchor !== node.ownerDocument.body
      ? stableAnchorSelector(anchor)
      : null;
    if (anchor && anchor !== node.ownerDocument.documentElement && anchor !== node.ownerDocument.body && !prefix) {
      return null;
    }
    const path = parts.join(" > ");
    if (!path) return prefix;
    return prefix ? `${prefix} > ${path}` : path;
  }

  function nearestStableAncestor(node) {
    let current = node.parentElement;
    while (current) {
      if (stableAnchorSelector(current)) return current;
      current = current.parentElement;
    }
    return node.ownerDocument.body || node.ownerDocument.documentElement;
  }

  function xpathLiteral(value) {
    if (!value.includes("'")) return `'${value}'`;
    if (!value.includes('"')) return `"${value}"`;
    return "concat('" + value.replace(/'/g, "',\"'\",'") + "')";
  }

  function relativeXPath(node) {
    const tag = node.tagName.toLowerCase();
    if (node.id && isStableId(node.id)) {
      return `//*[@id=${xpathLiteral(node.id)}]`;
    }
    for (const attr of STABLE_ATTRS) {
      const value = node.getAttribute && node.getAttribute(attr);
      if (!value) continue;
      const xpath = `//${tag}[@${attr}=${xpathLiteral(value)}]`;
      if (uniqueXPath(node, xpath)) return xpath;
    }
    const parts = [];
    let current = node;
    while (current && current.nodeType === 1) {
      const name = current.tagName.toLowerCase();
      const index = nthOfType(current);
      parts.unshift(sameTagCount(current) > 1 ? `${name}[${index}]` : name);
      if (current.id && isStableId(current.id) && current !== node) {
        parts.unshift(`*[@id=${xpathLiteral(current.id)}]`);
        break;
      }
      current = current.parentElement;
    }
    return `//${parts.join("/")}`;
  }

  function uniqueXPath(node, xpath) {
    try {
      const doc = node.ownerDocument;
      const result = doc.evaluate(xpath, scopeOf(node), null, XPathResult.ORDERED_NODE_SNAPSHOT_TYPE, null);
      return result.snapshotLength === 1 && result.snapshotItem(0) === node;
    } catch (_err) {
      return false;
    }
  }

  function absoluteXPath(node) {
    if (!node || node.nodeType !== 1) {
      return { xpath: null, limitation: "no element was available for an absolute XPath" };
    }
    if (node.getRootNode() !== node.ownerDocument) {
      return { xpath: null, limitation: "shadow DOM nodes do not have a document XPath" };
    }
    const parts = [];
    let current = node;
    while (current && current.nodeType === 1) {
      const tag = current.tagName.toLowerCase();
      const parent = current.parentElement;
      let index = 1;
      if (parent) {
        let seen = 0;
        for (const child of parent.children) {
          if (child.tagName === current.tagName) {
            seen += 1;
            if (child === current) index = seen;
          }
        }
      }
      parts.unshift(`${tag}[${index}]`);
      current = parent;
    }
    if (!parts.length) {
      return { xpath: null, limitation: "absolute XPath could not be built" };
    }
    const xpath = `/${parts.join("/")}`;
    try {
      const result = node.ownerDocument.evaluate(
        xpath,
        node.ownerDocument,
        null,
        XPathResult.ORDERED_NODE_SNAPSHOT_TYPE,
        null
      );
      if (result.snapshotLength !== 1 || result.snapshotItem(0) !== node) {
        return { xpath: null, limitation: "absolute XPath was not unique in the owning document" };
      }
    } catch (_err) {
      return { xpath: null, limitation: "absolute XPath could not be evaluated in the owning document" };
    }
    return { xpath, limitation: null };
  }

  function buildSelector(node) {
    if (!node || node.nodeType !== 1) {
      return { selector: null, kind: null, unique: false };
    }
    const direct = stableAnchorSelector(node);
    if (direct) return { selector: direct, kind: "css", unique: true };

    const anchor = nearestStableAncestor(node);
    const relative = relativeFrom(anchor, node);
    if (relative && uniqueCss(node, relative)) {
      return { selector: relative, kind: "css", unique: true };
    }

    const xpath = relativeXPath(node);
    if (xpath && uniqueXPath(node, xpath)) {
      return { selector: xpath, kind: "xpath", unique: true };
    }
    return {
      selector: relative || xpath,
      kind: relative ? "css" : "xpath",
      unique: false,
    };
  }

  function querySelectorIn(root, selector, kind) {
    if (!selector) return [];
    if (kind === "xpath" || selector.startsWith("//") || selector.startsWith("(//")) {
      const doc = root.ownerDocument || root;
      const shadow = root.nodeType === 11 ? root : null;
      const context = shadow ? shadow.host : root;
      const result = doc.evaluate(
        selector,
        context,
        null,
        XPathResult.ORDERED_NODE_SNAPSHOT_TYPE,
        null
      );
      const nodes = [];
      for (let i = 0; i < result.snapshotLength; i += 1) {
        const item = result.snapshotItem(i);
        if (!shadow || shadow.contains(item)) nodes.push(item);
      }
      return nodes;
    }
    return Array.from(root.querySelectorAll(selector));
  }

  root.UniRecorderSelector = {
    buildSelector,
    absoluteXPath,
    querySelectorIn,
    isStableId,
  };
})(typeof globalThis !== "undefined" ? globalThis : window);
