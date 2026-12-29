// All executable code is bundled. The VM has no filesystem or network bindings.
// Only the original figure grammar passes through as markup.
function safeFigure(html, reserved) {
  const errors = figureErrors(html, reserved);
  if (errors.length) throw Error(errors.join(", "));
  // Require balanced markup, quoted attributes and literal local paint references
  // in addition to the kit's element, class, style and attribute allowlists.
  const stack = [];
  const tokens = html.replace(/<!--[\s\S]*?-->/g, "").replace(/<\/?([\w-]+)((?:\s+[\w-]+\s*=\s*(?:"[^"<>]*"|'[^'<>]*'))*)\s*(\/?)>/g,
    (tag, name, attrs, closed) => {
      if (tag.startsWith("</")) {
        if (attrs || closed || stack.pop() !== name) throw Error("Unbalanced figure");
      } else if (!closed && name !== "br") stack.push(name);
      for (const [, key, , value] of attrs.matchAll(/([\w-]+)\s*=\s*(["'])(.*?)\2/gs)) {
        if (/^(?:fill|stroke|marker-.+|style|id)$/i.test(key) && /[&\\]|\/\*|url\((?!#[\w-]+\))/i.test(value))
          throw Error("Only local figure references are permitted");
        if (key === "id") reserved.add(value);
      }
      return "";
    });
  if (stack.length || /[<>]/.test(tokens)) throw Error("Malformed figure markup");
}

function normalizePage(o) {
  const p = o.page;
  const items = o.items.map(it => ({...it, figure:it.figure?.html ? it.figure : null,
    already_raised:it.already_raised?.by ? it.already_raised : null}));
  return {...p, version:1, takeaway:o.summary, items,
    effort:{level:o.effort, deciding:o.reason, dimensions:p.dimensions, note:p.note},
    absence_checks:o.absences.map(a => ({claim:a.claim,search:a.search,result:a.evidence}))};
}

function validatePage(items, ledger) {
  const diff = {newPaths:new Set(),oldPaths:new Set()};
  const {errors} = lint(items,{diff,brief:{},ledger});
  if (errors.length) throw Error(errors.join("; ").slice(0,800));
  const reserved = new Set([...PAGE_IDS,"trail-evidence","findings","coverage","changes"]);
  for (const item of items.items) {
    if (reserved.has(item.id) || /^(finding|change)-[0-9]+$/.test(item.id)) throw Error("Reserved item id");
    reserved.add(item.id);
  }
  safeFigure(items.structure.html,reserved);
  for (const item of items.items) if (item.figure) safeFigure(item.figure.html,reserved);
}

// Trails already computes claim-bound corrections, including the recheck.
function pageCheckView(check) {
  const rows = check?.corrections || [];
  return {all:()=>rows,get:key=>rows.find(c=>c.key===key)};
}

function checks(v) {
  const notes = v.page_check?.annotations;
  if (!notes) return {status:v.check_requested?"unavailable":"disabled"};
  const count = verdict => notes.filter(n=>n.verdict===verdict).length;
  const corrections = notes.filter(n=>n.verdict!=="supported").map(n=>{
    const [kind,id] = n.id.split(".");
    const key = kind==="item"||kind==="ledger" ? kind+":"+id : "claim:"+(id||kind);
    return {kind,id,key,verdict:n.verdict,reason:n.recheck?.evidence||n.evidence,
      claim:v.absences?.find(a=>a.id===id)?.claim||id,response:n.reason,
      state:n.state==="aligned"?"corrected":n.state==="kept"?"kept":"open"};
  });
  return {status:v.page_check.status||"applied", checked:notes.filter(n=>n.id.startsWith("item.")).length,
    wrong:count("wrong"),unsupported:count("unsupported"),misleading:count("misleading"),
    claims_flagged:corrections.filter(c=>c.key.startsWith("claim:")).length,
    absence_wrong:corrections.filter(c=>c.kind==="absence").length,
    ledger_corrections:corrections.filter(c=>c.kind==="ledger").length,corrections};
}

function verdict(v) {
  const [critical,important,recommended,nit]=v.counts;
  const unresolved=v.alignment?.open||0;
  const limits=[];
  if(v.coverage_gaps.length) limits.push(v.coverage_gaps.length+" coverage gap(s) · see full evidence");
  if(v.coverage_notes.length) limits.push(v.coverage_notes.length+" coverage note(s) in full evidence");
  if(v.optional_failures.length) limits.push(v.optional_failures.length+" optional step(s) unavailable");
  const disputes=v.page_check?.annotations?.filter(n=>n.state==="open").length;
  if(disputes) limits.push(disputes+" disputed page claim(s) · see full evidence");
  if (v.stale) limits.push("The pull request changed after this review");
  if (v.findings_edited) limits.push("Findings were edited after the walkthrough");
  if (v.escalate) limits.push("The reviewer recommends closer inspection");
  const posture = critical ? "do_not_merge" : important||unresolved||v.state==="incomplete" ? "merge_after_fixes":"merge_ready_with_followups";
  return {depth:v.program,counts:{critical,important,recommended,nit},
    verdict:{posture,label:v.posture}, incomplete:v.state==="incomplete",
    limits, contested_unresolved:unresolved, draft_blocked:v.draft_blockers.join("; "),
    cross_check:{...v.votes,status:v.audit_status,down_tiered:v.votes.lowered,struck:v.votes.contested},
    findings:v.findings.filter(f=>!f.pre_existing && (f.group==="findings"||f.resolution==="restore") &&
        ["critical","important"].includes(f.tier))
      .map(f=>({...f,summary:f.body}))};
}

function savedPage(v) {
  // Earlier versions never collected dimension ratings or proof classifications.
  // Keep the original evidence and explicitly mark missing fields.
  const [level, ...reason]=(v.effort||"Unknown").split(" - ");
  const items=v.items.map((it,i)=>({id:"topic-"+(i+1),title:it.title,type:"decision",
    declared:it.declared,
    what:it.before+"\n\n"+it.after,decide:it.decision,
    already_raised:it.raised_by?{by:it.raised_by,source:"PR discussion"}:null,
    refs:[{path:it.path,lines:String(it.line),side:"new"}]}));
  DECLARED.unknown=["intent unclear",""];
  const first=v.items[0];
  const pair=["before","after"].map(side=>'<div><p class="lab">'+side+'</p><p>'+fmt(first[side])+'</p></div>').join("");
  return {title:v.title||v.target,takeaway:v.overview.split("\n\n")[0],
    effort:{level,deciding:reason.join(" - ")||"Saved assessment",dimensions:DIMENSIONS.map(name=>({name,risk:"unknown",value:"unrated",evidence:"Not recorded in the saved review"}))},
    structure:v.saved_chart ? {html:v.saved_chart,caption:"Expected behaviour from the saved review."} :
        {html:'<div class="pair">'+pair+'</div>',caption:first.title},items,
    proof:v.items.map(it=>({behaviour:it.title,detail:it.proof,evidence:"unclassified"}))};
}

function trails(v) {
  nativePage = true;
  const ledger={entries:(v.entries||[]).map(e=>({...e,consequence:e.evidence,unverified:e.next_check,
    old_ref:e.path?{path:e.path,lines:String(e.old_line),side:"old"}:null}))};
  const [repo,pr_number]=v.target.split("#");
  const brief={repo,pr_number,head_sha:v.head,pr_url:"https://github.com/"+repo+"/pull/"+pr_number};
  const items=v.presentation?normalizePage(v.presentation):savedPage(v);
  if (v.presentation) validatePage(items,ledger);
  else EVIDENCE.unclassified="not classified";
  reviewLink=r=>{
    const line=parseLines(r.lines)?.[0];
    if (!line || !r.path) return null;
    if(v.replay||r.side==="old") return "https://github.com/"+repo+"/blob/"+(r.side==="old"?v.diff_base:v.head)+"/"+r.path.split("/").map(encodeURIComponent).join("/")+"#L"+line;
    return "#collie-review?pr="+encodeURIComponent(v.target)+"&file="+encodeURIComponent(r.path)+"&line="+line+"&side=new";
  };
  const check=checks(v);
  if(!v.presentation) for(const c of check.corrections||[]) {
    const i=v.items.findIndex(it=>it.id===c.id);
    if(c.kind==="item"&&i>=0)c.key="item:"+items.items[i].id;
  }
  return renderPage(items,verdict(v),brief,{files:[]},ledger,check,null);
}
