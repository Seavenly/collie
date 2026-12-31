// Runs only in a disposable local preview. Measure before rearranging figures.
const sheet = document.createElement("div");
Object.assign(sheet.style, {position:"absolute", inset:"0", padding:"12px",
  display:"grid", gap:"8px", gridTemplateColumns:"repeat(2,minmax(0,1fr))"});
const figures = [...document.querySelectorAll("#picture, #align figure")];
const rows = Math.max(1, Math.ceil(figures.length / 2));
sheet.style.gridTemplateRows = `repeat(${rows},minmax(0,1fr))`;
for (const figure of figures) {
  const warnings = new Set();
  const bounds = figure.getBoundingClientRect();
  if (figure.scrollWidth > figure.clientWidth + 1) warnings.add("overflow");
  for (const el of figure.querySelectorAll("svg text, [marker-end], [marker-start], .e, .ar")) {
    if (el.closest("defs,marker")) continue;
    const style = getComputedStyle(el);
    if (el.localName !== "text" && (style.stroke === "none" ||
        parseFloat(style.strokeWidth) === 0 || +style.strokeOpacity === 0 ||
        +style.opacity === 0 || style.stroke.endsWith(", 0)"))) warnings.add("check stroke");
    const box = el.getBoundingClientRect();
    const clip = el.ownerSVGElement?.getBoundingClientRect() || bounds;
    if (box.left < clip.left-1 || box.right > clip.right+1 ||
        box.top < clip.top-1 || box.bottom > clip.bottom+1) warnings.add("check clipping");
  }
  const cell = document.createElement("div");
  const title = document.createElement("div");
  title.textContent = [figure.id === "picture" ? "page.structure" :
    "item."+figure.closest("li").id, ...warnings].join(" | ");
  title.style.cssText = "font:bold 16px monospace;color:"+(warnings.size?"var(--md)":"var(--accent)");
  const copy = figure.cloneNode(true);
  Object.assign(copy.style,{width:bounds.width+"px",margin:"0",transformOrigin:"top left",
    transform:`scale(${Math.min(1,(innerWidth-32)/2/bounds.width,
      ((innerHeight-24-(rows-1)*8)/rows-24)/bounds.height)})`});
  cell.style.overflow = "hidden";
  cell.append(title, copy);
  sheet.append(cell);
}
document.body.replaceChildren(sheet);
