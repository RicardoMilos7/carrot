"use strict";
// The documentation page: reads the OpenAPI document of this application and draws it. Every text from the document
// goes in with textContent, never as markup.
(function () {
  var status = document.getElementById("status");
  var list = document.getElementById("operations");
  var root = document.documentElement;
  var themeButton = document.getElementById("theme");
  var spec = null;
  var authValues = {};

  function el(tag, text, className) {
    var node = document.createElement(tag);
    if (text !== undefined && text !== null) node.textContent = String(text);
    if (className) node.className = className;
    return node;
  }

  function isDark() {
    var chosen = root.getAttribute("data-theme");
    if (chosen) return chosen === "dark";
    return window.matchMedia("(prefers-color-scheme: dark)").matches;
  }
  function showTheme() { themeButton.setAttribute("aria-pressed", isDark() ? "true" : "false"); }
  try {
    var saved = window.localStorage.getItem("turnip-docs-theme");
    if (saved) root.setAttribute("data-theme", saved);
  } catch (e) { /* storage may be unavailable */ }
  showTheme();
  themeButton.addEventListener("click", function () {
    var next = isDark() ? "light" : "dark";
    root.setAttribute("data-theme", next);
    try { window.localStorage.setItem("turnip-docs-theme", next); } catch (e) { /* ignore */ }
    showTheme();
  });

  function resolve(schema) {
    var seen = 0;
    while (schema && schema.$ref && seen < 20) {
      schema = spec.components.schemas[schema.$ref.split("/").pop()];
      seen += 1;
    }
    return schema || {};
  }

  function typeName(schema) {
    if (!schema) return "";
    if (schema.$ref) return schema.$ref.split("/").pop();
    if (schema.anyOf) return schema.anyOf.map(typeName).join(" | ");
    if (schema.oneOf) return schema.oneOf.map(typeName).join(" | ");
    if (schema.enum) return "one of " + schema.enum.join(", ");
    if (schema.type === "array" && schema.items) return "array of " + typeName(schema.items);
    var type = Array.isArray(schema.type) ? schema.type.join(" | ") : (schema.type || "any");
    return schema.format ? type + " (" + schema.format + ")" : type;
  }

  // A sample value for a request body, made from its schema.
  function sample(schema, depth) {
    if (!schema || depth > 5) return null;
    if (schema.anyOf) return sample(schema.anyOf[0], depth);
    var s = resolve(schema);
    if (s.oneOf) return sample(s.oneOf[0], depth + 1);
    if (s.enum) return s.enum[0];
    var type = Array.isArray(s.type) ? s.type[0] : s.type;
    if (type === "object") {
      var out = {};
      Object.keys(s.properties || {}).forEach(function (name) { out[name] = sample(s.properties[name], depth + 1); });
      return out;
    }
    if (type === "array") return s.items ? [sample(s.items, depth + 1)] : (s.prefixItems || []).map(function (i) { return sample(i, depth + 1); });
    if (type === "integer" || type === "number") return s.minimum !== undefined ? s.minimum : 0;
    if (type === "boolean") return false;
    if (type === "string") {
      if (s.format === "email") return "user@example.com";
      if (s.format === "uri") return "https://example.com/";
      if (s.format === "uuid") return "00000000-0000-0000-0000-000000000000";
      if (s.format === "date-time") return "2026-01-01T00:00:00Z";
      return "string";
    }
    return null;
  }

  function constraints(schema) {
    var out = [];
    ["minLength", "maxLength", "minimum", "maximum", "minItems", "maxItems", "pattern"].forEach(function (key) {
      if (schema[key] !== undefined) out.push(key + " " + schema[key]);
    });
    return out.join(", ");
  }

  function table(headers, rows) {
    var wrap = el("div", null, "table");
    var t = el("table");
    var head = el("tr");
    headers.forEach(function (h) { var th = el("th", h); th.scope = "col"; head.appendChild(th); });
    var thead = el("thead");
    thead.appendChild(head);
    t.appendChild(thead);
    var body = el("tbody");
    rows.forEach(function (row) {
      var tr = el("tr");
      row.forEach(function (cell) { tr.appendChild(el("td", cell)); });
      body.appendChild(tr);
    });
    t.appendChild(body);
    wrap.appendChild(t);
    return wrap;
  }

  function fields(schema) {
    var s = resolve(schema);
    if (!s.properties) return null;
    var required = s.required || [];
    return table(["Field", "Type", "Required", "Rules and notes"], Object.keys(s.properties).map(function (name) {
      var p = s.properties[name];
      var notes = [constraints(resolve(p)), p.description].filter(Boolean).join(" - ");
      return [name, typeName(p), required.indexOf(name) >= 0 ? "yes" : "no", notes];
    }));
  }

  var counter = 0;
  function labelled(parent, text, input) {
    counter += 1;
    input.id = "field-" + counter;
    var label = el("label", text);
    label.htmlFor = input.id;
    parent.appendChild(label);
    parent.appendChild(input);
    return input;
  }

  function tryForm(method, path, op) {
    var form = el("form");
    form.appendChild(el("h3", "Try it"));
    var inputs = (op.parameters || []).map(function (p) {
      var input = el("input");
      input.required = !!p.required;
      input.autocomplete = "off";
      labelled(form, p.name + " (" + p.in + (p.required ? ", required" : "") + ")", input);
      return { param: p, input: input };
    });
    var bodyInput = null;
    var contentType = null;
    if (op.requestBody) {
      contentType = Object.keys(op.requestBody.content)[0];
      var schema = op.requestBody.content[contentType].schema;
      bodyInput = el("textarea");
      bodyInput.spellcheck = false;
      var value = sample(schema, 0);
      if (contentType === "application/json") bodyInput.value = JSON.stringify(value, null, 2);
      else if (contentType === "application/x-www-form-urlencoded") {
        bodyInput.value = Object.keys(value || {}).map(function (k) {
          return encodeURIComponent(k) + "=" + encodeURIComponent(value[k]);
        }).join("&");
      }
      labelled(form, "Body (" + contentType + ")", bodyInput);
    }
    var send = el("button", "Send request");
    send.type = "submit";
    form.appendChild(send);
    var result = el("div");
    result.setAttribute("role", "status");
    result.setAttribute("aria-live", "polite");
    form.appendChild(result);

    form.addEventListener("submit", function (event) {
      event.preventDefault();
      var url = path;
      var query = [];
      var headers = {};
      inputs.forEach(function (item) {
        var p = item.param;
        var v = item.input.value;
        if (p.in === "path") url = url.replace("{" + p.name + "}", encodeURIComponent(v));
        else if (v === "") return;
        else if (p.in === "query") query.push(encodeURIComponent(p.name) + "=" + encodeURIComponent(v));
        else if (p.in === "header") headers[p.name] = v;
        else if (p.in === "cookie") document.cookie = encodeURIComponent(p.name) + "=" + encodeURIComponent(v) + "; path=/; SameSite=Strict";
      });
      Object.keys(authValues).forEach(function (name) { if (authValues[name].value) headers[authValues[name].header] = authValues[name].prefix + authValues[name].value; });
      if (query.length) url += "?" + query.join("&");
      var options = { method: method.toUpperCase(), headers: headers, credentials: "same-origin" };
      if (bodyInput && method !== "get" && method !== "head") {
        options.body = bodyInput.value;
        if (contentType !== "multipart/form-data") headers["Content-Type"] = contentType;
      }
      result.textContent = "Sending...";
      fetch(url, options).then(function (response) {
        return response.text().then(function (text) {
          var shown = text;
          try { shown = JSON.stringify(JSON.parse(text), null, 2); } catch (e) { /* not JSON */ }
          var headerText = "";
          response.headers.forEach(function (v, k) { headerText += k + ": " + v + "\n"; });
          result.textContent = "";
          result.appendChild(el("p", method.toUpperCase() + " " + url + "\n" + response.status + " " + response.statusText));
          result.appendChild(el("pre", headerText));
          result.appendChild(el("pre", shown));
        });
      }).catch(function (error) { result.textContent = "The request failed: " + error.message; });
    });
    return form;
  }

  function operation(method, path, op) {
    var details = el("details", null, "op" + (op.deprecated ? " deprecated" : ""));
    var summary = el("summary");
    summary.appendChild(el("span", method, "method " + method));
    summary.appendChild(el("span", path, "path"));
    if (op.summary) summary.appendChild(el("span", op.summary, "muted"));
    if (op.deprecated) summary.appendChild(el("span", "deprecated", "badge"));
    if (op.security) summary.appendChild(el("span", "needs sign-in", "badge"));
    details.appendChild(summary);
    details.dataset.search = [method, path, op.summary, op.description, (op.tags || []).join(" "), op.operationId, op.deprecated ? "deprecated" : ""].join(" ").toLowerCase();
    var body = el("div", null, "body");
    details.appendChild(body);
    var drawn = false;
    details.addEventListener("toggle", function () {
      if (!details.open || drawn) return;
      drawn = true;
      if (op.description) body.appendChild(el("p", op.description));
      if (op.parameters) {
        body.appendChild(el("h3", "Parameters"));
        body.appendChild(table(["Name", "In", "Type", "Required", "Rules"], op.parameters.map(function (p) {
          return [p.name, p.in, typeName(p.schema), p.required ? "yes" : "no", constraints(p.schema || {})];
        })));
      }
      if (op.requestBody) {
        var type = Object.keys(op.requestBody.content)[0];
        var schema = op.requestBody.content[type].schema;
        body.appendChild(el("h3", "Request body: " + type + ", " + typeName(schema)));
        var t = fields(schema);
        if (t) body.appendChild(t);
      }
      body.appendChild(el("h3", "Responses"));
      body.appendChild(table(["Status", "Meaning", "Body"], Object.keys(op.responses).map(function (code) {
        var r = op.responses[code];
        var type = r.content ? Object.keys(r.content)[0] : "";
        return [code, r.description, type ? type + ": " + typeName(r.content[type].schema) : ""];
      })));
      var ok = Object.keys(op.responses)[0];
      var content = op.responses[ok].content;
      if (content && content["application/json"]) {
        var shape = fields(content["application/json"].schema);
        if (shape) { body.appendChild(el("h3", "Fields of the " + ok + " answer")); body.appendChild(shape); }
      }
      body.appendChild(tryForm(method, path, op));
    });
    return details;
  }

  function authForm() {
    var schemes = (spec.components && spec.components.securitySchemes) || {};
    var box = document.getElementById("auth-fields");
    Object.keys(schemes).forEach(function (name) {
      var s = schemes[name];
      var header = null;
      var prefix = "";
      if (s.type === "http") { header = "Authorization"; prefix = s.scheme === "basic" ? "Basic " : "Bearer "; }
      else if (s.type === "openIdConnect") { header = "Authorization"; prefix = "Bearer "; }
      else if (s.type === "apiKey" && s.in === "header") header = s.name;
      if (!header) return;
      var input = el("input");
      input.type = "password";
      input.autocomplete = "off";
      labelled(box, name + " (" + header + (prefix ? ", " + prefix.trim() + " token" : "") + ")", input);
      authValues[name] = { header: header, prefix: prefix, get value() { return input.value; } };
      document.getElementById("auth").hidden = false;
    });
  }

  function draw() {
    document.getElementById("title").textContent = spec.info.title;
    document.getElementById("version").textContent = "Version " + spec.info.version + " - OpenAPI " + spec.openapi;
    document.getElementById("about").textContent = spec.info.description || "";
    authForm();
    var groups = {};
    Object.keys(spec.paths).forEach(function (path) {
      Object.keys(spec.paths[path]).forEach(function (method) {
        var op = spec.paths[path][method];
        var tag = (op.tags && op.tags[0]) || "other";
        (groups[tag] = groups[tag] || []).push(operation(method, path, op));
      });
    });
    var count = 0;
    Object.keys(groups).sort().forEach(function (tag) {
      var section = el("section");
      section.appendChild(el("h2", tag));
      groups[tag].forEach(function (node) { section.appendChild(node); count += 1; });
      list.appendChild(section);
    });
    status.textContent = count + " operations";
  }

  document.getElementById("search").addEventListener("input", function (event) {
    var words = event.target.value.toLowerCase().split(/\s+/).filter(Boolean);
    var shown = 0;
    list.querySelectorAll("section").forEach(function (section) {
      var visible = 0;
      section.querySelectorAll("details.op").forEach(function (node) {
        var match = words.every(function (w) { return node.dataset.search.indexOf(w) >= 0; });
        node.hidden = !match;
        if (match) visible += 1;
      });
      section.hidden = visible === 0;
      shown += visible;
    });
    status.textContent = shown + " operations";
  });

  fetch(document.body.dataset.document, { credentials: "same-origin" })
    .then(function (r) { if (!r.ok) throw new Error("status " + r.status); return r.json(); })
    .then(function (json) { spec = json; draw(); })
    .catch(function (error) { status.textContent = "The document could not be loaded: " + error.message; });
})();
