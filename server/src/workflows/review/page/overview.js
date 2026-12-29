// Generated from review-flow 1514eb3cb88b2d5fd9179e2bf17af3569e5d70c4 by scripts/sync-review-page.py.

const LEVELS = ["Light", "Standard", "Deep"];
const DIMENSIONS = ["Blast radius", "Reversibility", "Architectural fit", "Safety net"];
const DIM_SHORT = { "Blast radius": "Blast", Reversibility: "Undo", "Architectural fit": "Fit", "Safety net": "Proof" };
const RISKS = ["low", "medium", "high", "unknown"];
const TYPES = {
  decision: ["decision", "t-decision"],
  "pattern-introduced": ["pattern introduced", "t-pattern"],
  "pattern-missed": ["pattern missed", "t-pattern"],
  "pattern-followed": ["pattern followed", "t-pattern"],
  "behaviour-change": ["behaviour change", "t-behaviour"],
  "bundled-unit": ["bundled unit", ""],
};
const DECLARED = { declared: ["declared", ""], undeclared: ["not in PR body", "undecl"], partly: ["partly declared", "undecl"] };
const EVIDENCE = { "test-run": "test run", "assertion-read": "assertion read", none: "none" };

// A claim that something is absent has to be backed by a recorded search.
// Each pattern names the noun an absence_checks claim must mention.
const ABSENCE = [
  [/\b(?:no|without(?: a| any)?)\s+(?:feature[- ])?(?:flag|flags|kill switch)\b/i, /flag|kill switch/i],
  [/\b(?:no|without(?: a| any)?)\s+(?:staged\s+)?rollout\b/i, /rollout|flag/i],
  [/\b(?:no|without(?: a| any)?)\s+(?:unit\s+|integration\s+)?tests?\b|\bnot (?:tested|covered)\b|\buntested\b/i, /test/i],
  [/\bnothing\s+(?:reads|uses|calls|checks|consumes)\b|\bno (?:callers?|readers?|consumers?)\b/i, /read|use|call|consum|caller/i],
];

// Figure markup allowlist (see pr-overview/REFERENCE.md, Figures).
const FIG_TAGS = new Set(["div", "span", "p", "b", "i", "em", "strong", "code", "small", "br", "sub", "sup", "ul", "ol", "li",
  "table", "thead", "tbody", "tfoot", "tr", "th", "td", "caption",
  "svg", "g", "defs", "marker", "rect", "circle", "ellipse", "line", "polyline", "polygon", "path", "text", "tspan", "title", "desc",
  "lineargradient", "radialgradient", "stop"]);
const FIG_ATTRS = new Set(["class", "id", "role", "aria-label", "aria-hidden", "title", "colspan", "rowspan", "style", "xmlns",
  "viewbox", "preserveaspectratio", "x", "y", "x1", "y1", "x2", "y2", "cx", "cy", "r", "rx", "ry", "dx", "dy", "width", "height",
  "d", "points", "transform", "fill", "fill-opacity", "stroke", "stroke-width", "stroke-opacity", "stroke-dasharray",
  "stroke-linecap", "stroke-linejoin", "opacity", "text-anchor", "dominant-baseline", "font-size", "font-weight", "font-style",
  "refx", "refy", "markerwidth", "markerheight", "markerunits", "orient", "marker-start", "marker-mid", "marker-end",
  "offset", "stop-color", "stop-opacity", "gradientunits", "gradienttransform"]);
const FIG_STYLE = new Set(["fill", "fill-opacity", "stroke", "stroke-width", "stroke-opacity", "stroke-dasharray", "opacity",
  "font-size", "font-weight", "font-style", "white-space", "text-anchor", "color", "text-align", "vertical-align"]);
const FIG_CLASSES = new Set(["pair", "lab", "fig", "scroll", "n", "s", "new", "key", "up", "old", "bad", "warn", "e", "gone",
  "ar", "ah", "loose", "tight", "tl", "grp", "grpt", "hd", "fl", "ef", "sm", "mt", "bar-b", "bar-a", "bar-r", "lg", "ax"]);
// The page's own anchors; a figure reusing one would hijack a link.
const PAGE_IDS = ["picture", "align", "align-top", "review", "proof", "level", "details", "ledger", "undeclared"];

function figureErrors(html, reserved) {
  const errs = new Set();
  // Comments are inert; drop them first so a tag inside one isn't judged.
  let rest = html.replace(/<!--[\s\S]*?-->/g, "");
  rest = rest.replace(/<\/?([a-zA-Z][\w:-]*)((?:\s+[^\s=>\/]+(?:\s*=\s*(?:"[^"]*"|'[^']*'|[^\s"'>]+))?)*)\s*\/?>/g, (tag, name, attrs) => {
    const n = name.toLowerCase();
    if (!FIG_TAGS.has(n)) { errs.add(`<${n}> is not allowed in a figure (allowed: the figure kit's HTML and SVG shapes)`); return ""; }
    for (const m of attrs.matchAll(/([^\s=>\/]+)(?:\s*=\s*("[^"]*"|'[^']*'|[^\s"'>]+))?/g)) {
      const a = m[1].toLowerCase();
      const v = (m[2] || "").replace(/^["']|["']$/g, "").replace(/&#?\w+;/g, " ");
      if (!FIG_ATTRS.has(a) && !/^data-[\w-]+$/.test(a)) { errs.add(`attribute ${a} is not allowed in a figure`); continue; }
      if (/url\(\s*["']?(?!#)/i.test(v) || /javascript:|expression\(|@import|\\/i.test(v)) errs.add(`attribute ${a}: only url(#local-id) references`);
      if (a === "id" && reserved.has(v.trim())) errs.add(`id "${v.trim()}" is one of the page's own anchors; rename it`);
      if (a === "class") {
        const bad = v.split(/\s+/).filter((c) => c && !FIG_CLASSES.has(c));
        if (bad.length) errs.add(`class ${bad.join(", ")} is not a figure kit class`);
      }
      if (a === "style") {
        for (const decl of v.split(";").map((x) => x.trim()).filter(Boolean)) {
          const [prop, ...val] = decl.split(":");
          const p = prop.trim().toLowerCase();
          if (!FIG_STYLE.has(p)) errs.add(`style property ${p} is not allowed in a figure`);
          else if (!/^[#\w\s.,%()+-]*$/.test(val.join(":")) || /url\(/i.test(val.join(":"))) errs.add(`style ${p}: plain values only`);
        }
      }
    }
    return "";
  });
  if (/[<>]/.test(rest)) errs.add("markup the lint can't parse (a stray < or >, or a <!DOCTYPE/CDATA); write text as &lt; and &gt;");
  return [...errs];
}

function isObj(v) {
  return v != null && typeof v === "object" && !Array.isArray(v);
}

function lint(items, { diff, repoDir, brief, ledger }) {
  const errors = [];
  const warnings = [];
  const need = (cond, msg) => { if (!cond) errors.push(msg); };
  const str = (v) => typeof v === "string" && v.trim().length > 0;
  if (!isObj(items)) return { errors: ["out/overview.items.json: the top level must be an object"], warnings };
  // Shapes first, so the semantic checks and the renderer can rely on them.
  const objs = (v, where, { required = false } = {}) => {
    if (v == null) { if (required) errors.push(`${where}: required`); return []; }
    if (!Array.isArray(v)) { errors.push(`${where}: must be a list`); return []; }
    v.forEach((x, i) => need(isObj(x), `${where}[${i}]: must be an object`));
    return v.filter(isObj);
  };
  const strs = (v, where) => {
    if (v == null) return;
    if (!Array.isArray(v)) errors.push(`${where}: must be a list`);
    else v.forEach((x, i) => need(typeof x === "string", `${where}[${i}]: must be a string`));
  };
  for (const k of ["effort", "structure"]) need(isObj(items[k]), `${k}: must be an object`);
  if (items.page_check_responses != null) {
    need(isObj(items.page_check_responses) && Object.values(items.page_check_responses).every((v) => typeof v === "string"),
      "page_check_responses: an object of correction key to a string reason");
  }
  objs(items.effort && items.effort.dimensions, "effort.dimensions");
  objs(items.structure && items.structure.refs, "structure.refs");
  objs(items.items, "items");
  objs(items.proof, "proof");
  objs(items.absence_checks, "absence_checks");
  objs(items.terms, "terms");
  strs(items.open_questions, "open_questions");
  objs(items.units, "units").forEach((u, i) => strs(u.files, `units[${i}].files`));
  for (const [i, it] of (Array.isArray(items.items) ? items.items : []).entries()) {
    if (!isObj(it)) continue;
    objs(it.refs, `items[${i}].refs`);
    strs(it.ledger_ids, `items[${i}].ledger_ids`);
    if (it.figure != null) need(isObj(it.figure), `items[${i}].figure: must be an object`);
    if (it.already_raised != null) need(isObj(it.already_raised), `items[${i}].already_raised: must be an object`);
  }
  for (const [i, p] of (Array.isArray(items.proof) ? items.proof : []).entries()) if (isObj(p)) objs(p.refs, `proof[${i}].refs`);
  if (errors.length) return { errors, warnings };

  need(str(items.title), "title: required");
  need(str(items.takeaway), "takeaway: required");
  const ef = items.effort || {};
  need(LEVELS.includes(ef.level), `effort.level: one of ${LEVELS.join(", ")}`);
  need(str(ef.deciding), "effort.deciding: name the dimension that decided the level");
  const dims = Array.isArray(ef.dimensions) ? ef.dimensions : [];
  for (const name of DIMENSIONS) {
    const d = dims.find((x) => x && x.name === name);
    if (!d) { errors.push(`effort.dimensions: "${name}" missing`); continue; }
    need(RISKS.includes(d.risk), `effort.dimensions[${name}].risk: one of ${RISKS.join(", ")}`);
    need(str(d.value), `effort.dimensions[${name}].value: a short self-describing value, e.g. "plain revert"`);
    need(str(d.evidence), `effort.dimensions[${name}].evidence: one line naming the file, resource or behavior`);
  }

  if (LEVELS.includes(ef.level) && DIMENSIONS.every((n) => dims.some((x) => x && x.name === n && RISKS.includes(x.risk)))) {
    const want = levelFor(dims);
    if (want !== ef.level) errors.push(`effort.level is ${ef.level}, but the dimension ratings give ${want} (see the review-effort rules); fix the level or the rating that is wrong`);
  }

  const sf = items.structure || {};
  need(str(sf.html), "structure.html: the before/after structure figure is required");
  need(str(sf.caption), "structure.caption: a sentence stating the takeaway");

  const list = Array.isArray(items.items) ? items.items : [];
  need(list.length > 0, "items: at least one item");
  need(list.length <= 10, `items: ${list.length} items; merge related ones (one item per decision a reader makes) to 8 or fewer`);
  if (list.length > 8 && list.length <= 10) warnings.push(`items: ${list.length} items; aim for 8 or fewer by merging related ones`);
  const ids = new Set();
  list.forEach((it, i) => {
    const at = `items[${i}]${it && it.id ? ` (${it.id})` : ""}`;
    need(str(it.id) && /^[a-z0-9-]+$/i.test(it.id), `${at}.id: letters, digits and dashes`);
    if (it.id) { need(!ids.has(it.id), `${at}.id: duplicate`); ids.add(it.id); }
    need(str(it.title), `${at}.title: a heading that states the point`);
    need(it.type in TYPES, `${at}.type: one of ${Object.keys(TYPES).join(", ")}`);
    need(it.declared in DECLARED, `${at}.declared: one of ${Object.keys(DECLARED).join(", ")}`);
    need(str(it.what), `${at}.what: required`);
    need(Array.isArray(it.refs) && it.refs.length > 0, `${at}.refs: at least one path:lines reference`);
    if (it.already_raised != null) need(str(it.already_raised.by) && str(it.already_raised.source), `${at}.already_raised: { by, source }`);
    if (it.figure != null) {
      need(str(it.figure.html), `${at}.figure.html: required when figure is set`);
      need(str(it.figure.caption), `${at}.figure.caption: a sentence stating the takeaway`);
    }
  });

  const proof = Array.isArray(items.proof) ? items.proof : [];
  need(proof.length > 0, "proof: one entry per risky behaviour, saying what would catch it going wrong");
  proof.forEach((p, i) => {
    need(str(p.behaviour), `proof[${i}].behaviour: required`);
    need(p.evidence in EVIDENCE, `proof[${i}].evidence: one of ${Object.keys(EVIDENCE).join(", ")}`);
    need(str(p.detail), `proof[${i}].detail: which test or check, or why there is none`);
  });

  // Safety net follows from the proof rows on the riskiest changed path: if
  // nothing before production would catch one of them, it is High.
  const riskiest = proof.filter((p) => p.riskiest === true);
  need(riskiest.length > 0, "proof: mark the rows on the riskiest changed path with \"riskiest\": true");
  const net = dims.find((x) => x && x.name === "Safety net");
  if (net && riskiest.length) {
    if (riskiest.some((p) => p.evidence === "none") && net.risk !== "high") {
      errors.push(`effort Safety net is ${net.risk}, but a riskiest-path proof row has no check before production; that makes it high`);
    } else if (riskiest.every((p) => p.evidence !== "test-run") && net.risk === "low") {
      errors.push("effort Safety net is low, but no riskiest-path proof row has a test that ran; that makes it at least medium");
    }
  }

  // Figures are inlined as markup, so they pass an allowlist: the figure
  // kit's elements, attributes and classes, nothing that can script, load,
  // restyle the page or pose as part of it.
  const reserved = new Set([...PAGE_IDS, ...list.map((it) => it && it.id).filter(Boolean)]);
  const figures = [["structure.html", sf.html], ...list.map((it, i) => [`items[${i}].figure.html`, it && it.figure && it.figure.html])].filter(([, f]) => typeof f === "string");
  for (const [where, f] of figures) for (const e of figureErrors(f, reserved)) errors.push(`${where}: ${e}`);

  // Every ref must exist on its side.
  const refs = [...(sf.refs || []), ...list.flatMap((it) => it.refs || []), ...proof.flatMap((p) => p.refs || [])];
  for (const r of refs) checkRef(r, { diff, repoDir, brief, errors, warnings });

  // Absence claims need a recorded search.
  const checks = Array.isArray(items.absence_checks) ? items.absence_checks : [];
  checks.forEach((c, i) => need(str(c.claim) && str(c.search) && str(c.result), `absence_checks[${i}]: { claim, search, result }`));
  for (const [where, text] of proseFields(items)) {
    for (const [pat, noun] of ABSENCE) {
      const m = String(text).match(pat);
      if (m && !checks.some((c) => noun.test(String(c.claim || "")))) {
        errors.push(`${where}: "${m[0]}" claims an absence; search the checkout and record it in absence_checks (claim, search, result), or drop the claim`);
      }
    }
  }

  // Every guarantee the ledger found lost or changed, and the PR body doesn't
  // declare, has to reach the page through some item.
  if (ledger && Array.isArray(ledger.entries)) {
    const byId = new Map(ledger.entries.map((e) => [e.id, e]));
    const covered = new Set();
    for (const it of list) {
      for (const id of it.ledger_ids || []) {
        if (!byId.has(id)) errors.push(`items(${it.id}).ledger_ids: no ledger entry ${id}`);
        covered.add(id);
      }
    }
    for (const e of ledger.entries) {
      if ((e.status === "lost" || e.status === "changed") && e.declared !== "declared" && !covered.has(e.id)) {
        errors.push(`ledger ${e.id} (${e.status}, ${e.declared}: ${String(e.guarantee || "").slice(0, 120)}) is on no item; cover it in an item's ledger_ids`);
      }
    }
  }

  const firstScreen = [items.title, items.takeaway, ...dims.map((d) => d && d.value), ...list.slice(0, 4).map((it) => it.title)]
    .join(" ").split(/\s+/).filter(Boolean).length;
  if (firstScreen > 250) warnings.push(`first screen is ${firstScreen} words; aim for about 250`);
  return { errors, warnings };
}

function levelFor(dims) {
  const r = (n) => {
    const v = (dims.find((d) => d.name === n) || {}).risk;
    return v === "unknown" ? "medium" : v;
  };
  const blast = r("Blast radius"), undo = r("Reversibility"), fit = r("Architectural fit"), net = r("Safety net");
  const all = [blast, undo, fit, net];
  if ((blast === "high" && (undo === "high" || net === "high")) || fit === "high") return "Deep";
  if (!all.includes("high") && undo === "low" && fit === "low" && all.filter((x) => x === "medium").length <= 1) return "Light";
  return "Standard";
}

function checkRef(r, { diff, repoDir, brief, errors, warnings }) {
  const label = r && r.path ? `${r.path}:${r.lines || ""}` : JSON.stringify(r);
  if (!r || typeof r.path !== "string" || !r.path) { errors.push(`ref ${label}: path required`); return; }
  if (!["new", "old"].includes(r.side)) { errors.push(`ref ${label}: side must be "new" or "old"`); return; }
  const lines = parseLines(r.lines);
  if (r.lines != null && r.lines !== "" && !lines) { errors.push(`ref ${label}: lines must look like "12" or "12-20"`); return; }
  const rev = r.side === "new" ? brief.head_sha : oldSideRev(brief);
  if (!repoDir || !rev) {
    const inDiff = r.side === "new" ? diff.newPaths.has(r.path) : diff.oldPaths.has(r.path);
    if (!inDiff) warnings.push(`ref ${label}: no checkout to verify a path outside the diff`);
    return;
  }
}

function oldSideRev(brief) {
  return "diff_base_sha" in brief ? brief.diff_base_sha || null : brief.base_sha || null;
}

function parseLines(v) {
  if (v == null || v === "") return null;
  const m = String(v).match(/^(\d+)(?:-(\d+))?$/);
  if (!m) return null;
  const a = Number(m[1]);
  const b = m[2] ? Number(m[2]) : a;
  return a >= 1 && b >= a ? [a, b] : null;
}

function* proseFields(items) {
  yield ["title", items.title];
  yield ["takeaway", items.takeaway];
  for (const d of (items.effort && items.effort.dimensions) || []) yield [`effort.${d.name}`, `${d.value} ${d.evidence}`];
  yield ["structure.caption", (items.structure || {}).caption];
  for (const it of items.items || []) {
    for (const k of ["title", "what", "why", "decide"]) if (it[k]) yield [`items(${it.id}).${k}`, it[k]];
    if (it.figure && it.figure.caption) yield [`items(${it.id}).figure.caption`, it.figure.caption];
  }
  for (const [i, p] of (items.proof || []).entries()) yield [`proof[${i}]`, `${p.behaviour} ${p.detail}`];
  for (const [i, q] of (items.open_questions || []).entries()) yield [`open_questions[${i}]`, q];
}

// ---------- rendering ----------

const undeclaredOf = (ledger) =>
  ((ledger && ledger.entries) || []).filter((e) => (e.status === "lost" || e.status === "changed") && e.declared !== "declared");
// Couldn't be traced either way: shown apart, as open questions, never as a
// change the PR makes.
const unverifiedOf = (ledger) =>
  ((ledger && ledger.entries) || []).filter((e) => e.status === "unverified" && e.declared !== "declared");
const itemFor = (list, id) => list.find((it) => (it.ledger_ids || []).includes(id));

// The page check's corrections, each with its derived state (page-claims.js):
// open, corrected (the disputed content changed) or kept (the explainer said
// why it stands). Audits from before digests existed fall back to the old
// page_check_corrected marker.

function correctionNote(c, { short = false } = {}) {
  if (!c) return "";
  const reason = fmt(short ? firstSentence(c.reason, 160) : c.reason);
  if (c.state === "corrected") return short ? "changed after the page check" : `<p class="sub">Changed after the ${nativePage ? "page check" : "Codex page check"} found (${esc(c.verdict)}): ${reason}</p>`;
  const kept = c.state === "kept" ? ` · Kept by the explainer: ${fmt(c.response)}` : "";
  if (short) return `page check: ${esc(c.verdict)} - ${reason}${c.state === "kept" ? " (kept)" : ""}`;
  const serious = c.verdict === "wrong" || c.verdict === "unsupported" || c.kind === "absence" || c.kind === "ledger";
  return serious
    ? `<p class="warnline">⚠ ${nativePage ? "Page check" : "Page check (Codex)"}: ${esc(c.verdict)}. ${reason}${kept}</p>`
    : `<p class="sub">${nativePage ? "Page check note" : "Page check note (Codex)"}: ${esc(c.verdict)}. ${reason}${kept}</p>`;
}

// Built from the ledger, not the explainer's ranking, so a promise the PR breaks
// without saying so is always on the first screen. Entries nobody could trace
// either way follow, tagged unverified: open questions, not changes.
function undeclaredPanel(ledger, list, pc) {
  const rows = undeclaredOf(ledger).sort((a, b) => (a.declared === "undeclared" ? 0 : 1) - (b.declared === "undeclared" ? 0 : 1));
  const open = unverifiedOf(ledger);
  if (!rows.length && !open.length) return "";
  const n = rows.filter((e) => e.declared === "undeclared").length;
  const counts = [n ? `${n} not in the PR body` : "", rows.length - n ? `${rows.length - n} only partly declared` : "", open.length ? `${open.length} unverified` : ""].filter(Boolean).join(", ");
  const li = (e, tag, cls, text) => {
    const it = itemFor(list, e.id);
    const note = correctionNote(pc.get(`ledger:${e.id}`), { short: true });
    return `<li title="${esc(e.trigger ? `When: ${e.trigger}` : "")}"><span class="tag ${cls}">${tag}</span> ${it ? `<a href="#${esc(it.id)}">${fmt(text)}</a>` : fmt(text)}${note ? ` <span class="sub">· ${note}</span>` : ""}</li>`;
  };
  return `<section class="panel undecl-panel" id="undeclared"><p class="rowhead"><b>Behaviour changes the PR doesn't fully declare</b> <span>${counts} · from the behaviour ledger</span></p><ul>${[
    ...rows.map((e) => li(e, e.declared === "partly" ? "partly" : "undeclared", "undecl", firstSentence(e.consequence || e.guarantee))),
    ...open.map((e) => li(e, "unverified", "", `Couldn't confirm the head keeps: ${firstSentence(e.guarantee)} ${firstSentence(e.unverified || "", 160)}`)),
  ].join("")}</ul></section>`;
}

function firstSentence(text, max = 200) {
  const t = String(text || "").replace(/\s+/g, " ").trim();
  const m = t.match(/^(.+?[.?!])(\s|$)/);
  const one = m ? m[1] : t;
  return one.length > max ? one.slice(0, max - 1).trimEnd() + "…" : one;
}

function ledgerTable(ledger, list, pc, candidates) {
  const cut = candidates && candidates.truncated
    ? `<p class="warnline">⚠ Prep capped the removed-code candidates at ${candidates.candidates.length} of ${candidates.total}; the rest were not traced.</p>`
    : "";
  return `<details id="ledger"><summary>What the removed code promised, and where it went (${ledger.entries.length})</summary>${cut}<div class="scroll"><table><tr><th>Promise</th><th>Now</th><th>Declared</th><th>Consequence</th><th>Code</th></tr>${ledger.entries
    .map((e) => {
      const c = pc.get(`ledger:${e.id}`);
      const extra = [e.status === "unverified" && e.unverified ? `<span class="sub">Not verified: ${fmt(e.unverified)}</span>` : "", c ? correctionNote(c) : ""].filter(Boolean).join("");
      return `<tr><td>${fmt(e.guarantee)}</td><td>${esc(e.status)}</td><td>${esc(e.declared)}</td><td>${fmt(e.consequence || "")}${extra}</td><td>${[e.old_ref, e.new_ref].filter(Boolean).map(refHtml).join(" ")}</td></tr>`;
    })
    .join("")}</table></div><p class="sub">One agent's reading of the removed code; the items above verify the entries they build on.</p></details>`;
}

function esc(s) {
  return String(s == null ? "" : s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
}
// Text fields allow `code` and **bold**, nothing else.
function fmt(s) {
  return esc(s)
    .replace(/`([^`]+)`/g, "<code>$1</code>")
    .replace(/\*\*([^*]+)\*\*/g, "<b>$1</b>");
}

// Set by renderPage for the page it renders: a ref's Collie review link, or null.
let reviewLink = () => null;

function refHtml(r) {
  const short = r.path.split("/").slice(-2).join("/");
  const text = `${short}${r.lines ? `:${r.lines}` : ""}`;
  const href = reviewLink(r);
  const tag = href ? "a" : "span";
  const attrs = `class="ref${r.side === "old" ? " old" : ""}"${href ? ` href="${esc(href)}"` : ""} data-path="${esc(r.path)}" data-side="${esc(r.side)}" data-lines="${esc(r.lines || "")}" title="${esc(href ? `${r.path} - open in Collie's Review` : r.path)}"`;
  return `<${tag} ${attrs}>${esc(text)}</${tag}>`;
}
function refsHtml(refs) {
  return refs && refs.length ? `<span class="refs">${refs.map(refHtml).join("")}</span>` : "";
}

function tagsHtml(it, broken) {
  const [tl, tc] = TYPES[it.type];
  const [dl, dc] = DECLARED[it.declared];
  const tags = [`<span class="tag ${tc}">${esc(tl)}</span>`];
  if (it.declared !== "declared" || it.type !== "decision") tags.push(`<span class="tag ${dc}">${esc(dl)}</span>`);
  if ((it.ledger_ids || []).some((id) => !broken || broken.has(id))) tags.push(`<span class="tag t-behaviour">removed guarantee</span>`);
  if (it.already_raised) tags.push(`<span class="tag raised" title="${esc(it.already_raised.source)}">already raised by ${esc(it.already_raised.by)}</span>`);
  return `<div class="tags">${tags.join("")}</div>`;
}

function header(brief, diff, title) {
  const sha = brief.head_sha ? ` · head ${esc(String(brief.head_sha).slice(0, 7))}` : "";
  const size = diff.files.length ? ` · ${diff.files.length} files, +${diff.added} / −${diff.removed}` : "";
  return `<p class="eyebrow">#${esc(brief.pr_number || "?")}${brief.repo ? ` · ${esc(brief.repo)}` : ""}${sha}${size}</p>
  <h1>${fmt(title)}</h1>`;
}

function nav(brief, entries) {
  return `<nav class="top" aria-label="Sections"><div class="wrap"><b>PR ${esc(brief.pr_number || "")}</b>${entries
    .map(([id, label]) => `<a href="#${id}">${esc(label)}</a>`)
    .join("")}</div></nav>`;
}

// The page check's summary, beside the review whatever state the review is in.
function pageCheckParts(check, pc) {
  const parts = [];
  if (check && check.status) {
    const c = check;
    const all = pc ? pc.all() : [];
    const state = (k) => all.filter((x) => x.state === k).length;
    const fixes = all.length ? ` Of ${all.length} flagged: ${state("corrected")} changed, ${state("kept")} kept with a reason, ${state("open")} open.` : "";
    if (c.status === "applied" || c.status === "partial") {
      parts.push(`<p class="genby">${nativePage ? "Page check" : "Page check (Codex)"}: ${c.checked} items checked; ${c.wrong} wrong, ${c.misleading} misleading, ${c.unsupported} unsupported; ${c.claims_flagged || 0} page claim(s) flagged; ${c.absence_wrong} absence claim(s) not confirmed; ${c.ledger_corrections} ledger correction(s).${fixes}</p>`);
      if (c.status === "partial") parts.push(`<p class="warnline">⚠ Page check incomplete: ${fmt(c.reason || "some claims got no verdict")}; those parts of the page are unchecked.</p>`);
      for (const a of all.filter((x) => x.kind === "absence" && x.state !== "corrected")) {
        parts.push(`<p class="warnline">⚠ Absence claim "${fmt(a.claim)}" - page check: ${esc(a.verdict)}. ${fmt(a.reason)}${a.state === "kept" ? ` · Kept by the explainer: ${fmt(a.response)}` : ""}</p>`);
      }
    } else {
      parts.push(`<p class="genby">Page check: ${esc(c.status)}${c.reason ? ` - ${esc(c.reason)}` : ""}.</p>`);
    }
  }
  return parts;
}

function reviewBlockHtml(block, check, pc) {
  if (!block) {
    return `<section class="panel review" id="review"><p class="verdict pending">Review still running</p>
  <p class="sub">The verdict and findings are added when the review finishes and this page is re-rendered.</p>${pageCheckParts(check, pc).join("\n")}</section>`;
  }
  if (block.failed) {
    return `<section class="panel review p-do_not_merge" id="review"><p class="verdict">Review verdict: unavailable</p>
  <p class="warnline">⚠ The review failed to render, so no verdict or draft exists: ${fmt(block.error || "see out/render-error.log")}. Read review.md, fix comments.json and re-render.</p></section>`;
  }
  const v = block.verdict || {};
  const c = block.counts || {};
  const parts = [];
  const unverified = [...(block.codex_raised || []), ...(block.page_raised || [])].filter((f) => f.tier === "critical" || f.tier === "important").length;
  parts.push(`<p class="verdict">Review verdict: ${esc(v.label || v.posture || "unknown")}${block.incomplete ? ` <span class="pending">· incomplete review</span>` : ""}${unverified ? ` <span class="pending">· ${unverified} unverified important outcome(s) to confirm first</span>` : ""}</p>`);
  // What the review didn't do, beside the verdict it qualifies.
  if ((block.limits || []).length) parts.push(`<p class="warnline">⚠ Review limits: ${block.limits.map(fmt).join("; ")}.</p>`);
  if (v.rationale) parts.push(`<p class="sub${v.rationale_stale ? " stale" : ""}" style="margin:0">${fmt(v.rationale)}${v.rationale_stale ? " (written before the Codex cross-check)" : ""}</p>`);
  for (const cav of v.caveats || []) parts.push(`<p class="warnline">⚠ ${fmt(cav)}</p>`);
  const cc = block.cross_check;
  const ccChip = !cc ? `${nativePage ? "Independent cross-check:" : "Codex cross-check:"} off` : cc.status === "applied" || cc.status === "partial"
    ? `${nativePage ? "Independent cross-check:" : "Codex cross-check:"} ${cc.status} (kept ${cc.kept}, down-tiered ${cc.down_tiered}, strengthened ${cc.strengthened}, contested ${cc.struck}, raised ${cc.raised}${cc.unreviewed ? `, ${cc.unreviewed} not audited` : ""})`
    : `${nativePage ? "Independent cross-check:" : "Codex cross-check:"} ${cc.status}${cc.reason ? ` - ${cc.reason}` : ""}`;
  parts.push(`<div class="counts">
    <span class="chip ${c.critical ? "high" : "low"}">${c.critical || 0} critical</span>
    <span class="chip ${c.important ? "medium" : "low"}">${c.important || 0} important</span>
    <span class="chip">${(c.recommended || 0) + (c.nit || 0)} smaller, in review.md</span>
    <span class="chip">depth ${esc(block.depth)}</span>
    <span class="chip">${esc(ccChip)}</span></div>`);
  if (block.draft_blocked) parts.push(`<p class="warnline">⚠ No draft: ${fmt(block.draft_blocked)}</p>`);
  if (block.contested_unresolved) parts.push(`<p class="warnline">⚠ ${block.contested_unresolved} contested finding(s) need your call.</p>`);
  if ((block.findings || []).length) {
    parts.push(`<p style="margin:0 0 4px"><b>Critical and important findings</b></p><ul>${block.findings
      .map((f) => `<li><span class="tag ${f.tier === "critical" ? "undecl" : "t-behaviour"}">${esc(f.tier)}</span> ${fmt(f.summary)} ${f.path ? refHtml({ path: f.path, side: f.side === "LEFT" ? "old" : "new", lines: f.line ? String(f.line) : "" }) : ""}</li>`)
      .join("")}</ul>`);
  }
  if ((block.codex_raised || []).length) {
    parts.push(`<p style="margin:0 0 4px"><b>Raised by Codex, not verified by the review</b></p><ul>${block.codex_raised
      .map((f) => `<li>${f.tier ? `<span class="tag">${esc(f.tier)}</span> ` : ""}${fmt(f.summary)} ${f.path ? refHtml({ path: f.path, side: "new", lines: f.line ? String(f.line) : "" }) : ""}</li>`)
      .join("")}</ul>`);
  }
  if ((block.page_raised || []).length) {
    parts.push(`<p style="margin:0 0 4px"><b>Raised by the page check, not covered by a review finding</b></p><ul>${block.page_raised
      .map((f) => `<li><span class="tag">${esc(f.tier)}</span> ${fmt(f.summary)} ${f.item_id ? `<a href="#${esc(f.item_id)}">item</a> ` : ""}${f.path ? refHtml({ path: f.path, side: "new", lines: f.line ? String(f.line) : "" }) : ""}</li>`)
      .join("")}</ul>`);
  }
  if ((block.decisions || []).length) {
    const linkOf = new Map(((check && check.decision_links) || []).filter((l) => l.item_id).map((l) => [l.decision, l.item_id]));
    parts.push(`<p style="margin:0 0 4px"><b>Decisions the review left to you</b></p><ul>${block.decisions
      .map((d, i) => `<li>${fmt(d)}${linkOf.has(i) ? ` <a href="#${esc(linkOf.get(i))}">See item</a>` : ""}</li>`)
      .join("")}</ul>`);
  }
  parts.push(...pageCheckParts(check, pc));
  parts.push(`<p class="genby">${nativePage ? "Built from the saved Trails review." : "Built from the review's comments.json by render-review.js."} The effort level above says how hard to look; the verdict says what the review found.</p>`);
  const tone = unverified && v.posture === "merge_ready_with_followups" ? "merge_after_fixes" : v.posture;
  return `<section class="panel review p-${esc(tone)}" id="review">${parts.join("\n")}</section>`;
}

function renderPage(items, block, brief, diff, ledger, check, candidates) {
  const pc = pageCheckView(check, items, ledger);
  // Only a guarantee the head loses or changes earns the tag.
  const broken = new Set(((ledger && ledger.entries) || []).filter((e) => e.status === "lost" || e.status === "changed").map((e) => e.id));
  const itemNote = (id) => pc.get(`item:${id}`);
  const wrongOpen = (id) => { const c = itemNote(id); return c && c.verdict === "wrong" && c.state !== "corrected"; };
  const list = items.items;
  const ef = items.effort;
  const dim = (name) => ef.dimensions.find((d) => d.name === name);
  const top = list.slice(0, 4);
  const out = [];
  out.push(nav(brief, [["picture", "Picture"], ["align", "Align on"], ["review", "Review"], ["proof", "How it's proven"], ["level", `Why ${ef.level}`], ["details", "Details"]]));
  out.push(`<div class="wrap">`);
  out.push(`<header>${header(brief, diff, items.title)}
  <p class="takeaway">${fmt(items.takeaway)}</p>${correctionNote(pc.get("claim:takeaway"))}
  <div class="effort" aria-label="Review effort"><span class="level ${ef.level.toLowerCase()}">${esc(ef.level)}</span>${DIMENSIONS.map((n) => {
    const d = dim(n);
    return `<span class="chip ${esc(d.risk)}" title="${esc(d.evidence)}"><i>${esc(DIM_SHORT[n])}</i>${fmt(d.value)}</span>`;
  }).join("")}<a href="#level">why</a></div></header>`);

  out.push(`<div class="first">
  <figure class="panel" id="picture">${items.structure.html}
    <figcaption>${fmt(items.structure.caption)} ${refsHtml(items.structure.refs)}${correctionNote(pc.get("claim:structure"))}</figcaption></figure>
  <div id="align-top"><p class="rowhead"><b>Align on first</b> <span>ranked by what it costs if it's wrong · <a href="#align">all ${list.length}</a></span></p>
  <ol class="cards">${top.map((it, i) => `<li><a href="#${esc(it.id)}"><span class="num">${i + 1}</span><span class="ttl">${fmt(it.title)}</span></a>${tagsHtml(it, broken)}${wrongOpen(it.id) ? `<p class="warnline">⚠ page check: a claim here is wrong${itemNote(it.id).state === "kept" ? " (the explainer disagrees)" : ""}</p>` : ""}</li>`).join("")}</ol></div>
</div>`);

  out.push(undeclaredPanel(ledger, list, pc));
  out.push(reviewBlockHtml(block, check, pc));

  out.push(`<section id="align"><h2>What to align on</h2>
  <p class="sub">Decisions, patterns and behaviour changes in one list, most expensive to get wrong first.</p>
  <ol class="align">${list.map((it) => `<li id="${esc(it.id)}"><h3>${fmt(it.title)}</h3>${tagsHtml(it, broken)}
    ${correctionNote(itemNote(it.id))}
    <p>${fmt(it.what)}</p>
    ${it.why ? `<p><span class="k">Why it matters:</span> ${fmt(it.why)}</p>` : ""}
    ${it.figure ? `<figure class="fig">${it.figure.html}<figcaption>${fmt(it.figure.caption)}</figcaption></figure>` : ""}
    ${it.decide ? `<p><span class="k">To decide:</span> ${fmt(it.decide)}</p>` : ""}
    ${it.already_raised ? `<p class="sub">Already raised by ${esc(it.already_raised.by)} (${fmt(it.already_raised.source)}); this overview checked it and agrees.</p>` : ""}
    <div class="refs">${(it.refs || []).map(refHtml).join("")}</div></li>`).join("\n")}</ol></section>`);

  out.push(`<section id="proof"><h2>How it's proven</h2>
  <p class="sub">For each risky behaviour, what would catch it going wrong before users do.</p>
  <div class="panel"><table><tr><th>Behaviour</th><th>Evidence</th><th>What checks it</th></tr>${items.proof
    .map((p) => `<tr><td>${fmt(p.behaviour)}</td><td><span class="ev ${esc(p.evidence)}">${esc(EVIDENCE[p.evidence])}</span></td><td>${fmt(p.detail)} ${refsHtml(p.refs)}</td></tr>`)
    .join("")}</table></div></section>`);

  const det = [];
  det.push(`<details id="level"><summary>Why ${esc(ef.level)}: ${fmt(ef.deciding)}</summary><table><tr><th>Dimension</th><th>Rating</th><th>Evidence</th></tr>${ef.dimensions
    .map((d) => `<tr><td>${esc(d.name)}</td><td>${esc(d.risk)}: ${fmt(d.value)}</td><td>${fmt(d.evidence)}</td></tr>`)
    .join("")}</table>${ef.note ? `<p>${fmt(ef.note)}</p>` : ""}</details>`);
  if ((items.units || []).length) {
    det.push(`<details><summary>What the diff bundles</summary><table><tr><th>Unit</th><th>Files</th><th>Serves the stated purpose</th></tr>${items.units
      .map((u) => `<tr><td>${fmt(u.name)}${u.note ? `<br><span class="sub">${fmt(u.note)}</span>` : ""}</td><td>${(u.files || []).map((f) => `<code>${esc(f)}</code>`).join(" ")}</td><td>${u.serves_purpose === false ? "no" : "yes"}</td></tr>`)
      .join("")}</table></details>`);
  }
  if (ledger && (ledger.entries || []).length) det.push(ledgerTable(ledger, list, pc, candidates));
  if ((items.open_questions || []).length) det.push(`<details><summary>Open questions the sources don't settle</summary><ul>${items.open_questions.map((q) => `<li>${fmt(q)}</li>`).join("")}</ul></details>`);
  if ((items.terms || []).length) det.push(`<details><summary>Terms</summary><dl class="gl">${items.terms.map((t) => `<dt>${fmt(t.term)}</dt><dd>${fmt(t.definition)}</dd>`).join("")}</dl></details>`);
  out.push(`<section id="details">${det.join("\n")}</section>`);
  out.push(`<footer>${nativePage ? "Built by Collie" : "Built by render-overview.js"} from the explainer's items and the review block.${brief.pr_url ? ` PR: ${esc(brief.pr_url)}` : ""}</footer></div>`);
  return wrap(items.title, out.join("\n"));
}

function wrap(title, content) {
  return shell.replace("{{TITLE}}", () => esc(stripMarks(title))).replace("<!--CONTENT-->", () => content);
}
function stripMarks(s) {
  return String(s || "").replace(/[`*]/g, "");
}
let nativePage = false;
