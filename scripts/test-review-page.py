"""Compare the embedded renderer with review-flow on an existing, read-only run.

Usage: python3 scripts/test-review-page.py CONFIG_CLAUDE RUN_DIR OUTPUT_DIR [--screenshots]
Use trusted review-flow sources. Keep the output private like the source run.
"""
import os
from pathlib import Path
import subprocess
import sys

source, run, out = (Path(arg).resolve() for arg in sys.argv[1:4])
out.mkdir(mode=0o700, parents=True, exist_ok=True)
# Access the original pure functions without running its file-writing CLI.
reference = r"""
const [renderer,root,dest]=process.argv.slice(1);
const fs=require("fs"),path=require("path");
const load=require("module").createRequire(renderer);
const run=new Function("require","module","__filename","root","dest",
  fs.readFileSync(renderer,"utf8").replace(/^#!.*/,"")+'\n'+process.env.PAGE_COMPARE);
run(load,{exports:{}},renderer,root,dest);
"""
compare = """
const out = path.join(root,"out");
const read = name => readJson(path.join(out,name+".json"));
const brief = readBrief(path.join(root,"brief.md"));
const diff = parseDiff(readText(path.join(out,"pr.diff")));
const items = read("overview.items"), ledger = read("ledger"), block = read("review-block");
const check = read("page-check"), candidates = read("removed-candidates");
const repoDir = fs.existsSync(path.join(root,"repo/.git")) ? path.join(root,"repo") : null;
const problems = lint(items,{brief,diff,ledger,repoDir}).errors;
if (problems.length) throw Error(problems.join("; "));
const links = {};
const resolve = reviewLinker({brief,diff,repoDir});
reviewLink = r => links[JSON.stringify([r.path,r.side,String(r.lines||"")])] = resolve(r);
const html = renderPage(items,block,brief,diff,ledger,check,candidates);
fs.writeFileSync(path.join(dest,"reference.html"),html);
const corrections = pageCheckView(check,items,ledger).all();
fs.writeFileSync(path.join(dest,"input.json"),JSON.stringify({items,block,brief,
  diff:{files:diff.files,added:diff.added,removed:diff.removed},ledger,candidates,links,
  check:check?{...check,corrections}:null}));
"""
subprocess.run(["node", "-e", reference, source / "scripts/render-overview.js", run, out],
               env=dict(os.environ, PAGE_COMPARE=compare), check=True)
subprocess.run(["cargo", "test", "--locked", "--manifest-path", "server/Cargo.toml",
                "--lib", "review::page::tests::reference_page", "--", "--ignored"],
               env=dict(os.environ, COLLIE_PAGE_FIXTURE=str(out)), check=True)
expected = (out / "reference.html").read_bytes()
actual = (out / "collie.html").read_bytes()
assert expected == actual, "Rendered pages differ. Compare reference.html with collie.html"
print(f"PASS identical pr-v2 HTML ({len(actual)} bytes)")

if "--screenshots" in sys.argv[4:]:
    screenshot_test = r"""
const {chromium} = require("playwright");
const {pathToFileURL} = require("url");
const path = require("path");
const root = process.argv[1];
(async () => {
  const browser = await chromium.launch({executablePath:process.env.CHROMIUM_PATH});
  try {
    for (const width of [1360,390]) for (const colorScheme of ["dark","light"]) {
      const shots = [];
      for (const name of ["reference","collie"]) {
        const page = await browser.newPage({viewport:{width,height:990},colorScheme});
        await page.route(/^https?:/, route => route.abort());
        await page.goto(pathToFileURL(path.join(root,name+".html")).href);
        await page.evaluate(()=>document.fonts.ready);
        if(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth))
          throw Error("Report overflows at "+width);
        shots.push(await page.screenshot({fullPage:true,
          path:path.join(root,[name,width,colorScheme].join("-")+".png")}));
        await page.close();
      }
      if (!shots[0].equals(shots[1])) throw Error("Screenshot mismatch at "+width+" "+colorScheme);
      console.log("PASS identical screenshots",width,colorScheme);
    }
  } finally { await browser.close(); }
})().catch(e=>{console.error(e);process.exitCode=1});
"""
    subprocess.run(["node","-e",screenshot_test,out],check=True)
