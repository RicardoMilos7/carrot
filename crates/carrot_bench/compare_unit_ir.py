#!/usr/bin/env python3
"""Compare main and the candidate's optional lowered-unit cache on the same edit loop.

Example: python3 crates/carrot_bench/compare_unit_ir.py --baseline /tmp/main-carrot
         --candidate /tmp/new-carrot --output /tmp/cache-measure-1
Use a new empty directory. Results print and the generated applications stay there for inspection.
"""
import argparse
import os
import pathlib
import re
import statistics
import subprocess
import time

cli = argparse.ArgumentParser(description=__doc__)
cli.add_argument("--baseline", type=pathlib.Path, required=True)
cli.add_argument("--candidate", type=pathlib.Path, required=True)
cli.add_argument("--output", type=pathlib.Path, required=True)
cli.add_argument("--samples", type=int, default=7)
args = cli.parse_args()
if args.samples < 1:
    cli.error("--samples must be positive")
root = args.output.resolve()
root.mkdir(parents=True, exist_ok=True)
if any(root.iterdir()):
    cli.error("--output must be an empty directory")
main, cand = args.baseline.resolve(), args.candidate.resolve()
repo = pathlib.Path(__file__).resolve().parents[2]
os.environ["CARROT_PACKAGES"] = str(repo / "packages")
rows={}; wall={}; outputs={}; hits={}
for count in [16,128]:
 for mode in ['main','off','on']:
  d=root/f'ir-perf-{count}-{mode}'; d.mkdir(exist_ok=True); (d/'src').mkdir(exist_ok=True)
  (d/'carrot.toml').write_text('[package]\nname="probe"\nversion="0.1.0"\nedition="2027"\n[profile.dev]\ndebug-assertions=false\n')
  rows[count,mode]=[];wall[count,mode]=[]; outputs[count,mode]=[]; hits[count,mode]=[]
 for step in range(args.samples+2):
  for mode in (['main','off','on'] if step%2==0 else ['on','off','main']):
   d=root/f'ir-perf-{count}-{mode}'
   fs='fn edit(): i32 { '+str(20+step)+' }\n'
   for i in range(count):
    fs+=f'fn f{i}(n: i32): i32 {{\n    let mut x = n & 255\n'
    fs+=''.join(f'    x = ((x * 3) + {k}) & 255\n' for k in range(12))
    fs+='    x\n}\n'
   fs+='fn main() {\n let mut sum = edit()\n'+''.join(f' sum = sum + f{i}(sum)\n' for i in range(count))+' println("{sum}")\n}\n'
   (d/'src/main.ct').write_text(fs)
   env=dict(os.environ,CARROT_HOME=str(root/f'ir-perf-{mode}-home'),CARROT_CODEGEN_UNITS='4',CARROT_NO_LIBRARY_CODE='1',CARROT_TRACE_UNIT_IR='1',CARROT_UNIT_IR_CACHE='1' if mode=='on' else '0')
   start=time.perf_counter(); result=subprocess.run([main if mode=='main' else cand,'build','--backend=llvm','-v','-j','1','.','-o','program'],cwd=d,env=env,capture_output=True,text=True,check=True)
   elapsed=(time.perf_counter()-start)*1000; o=subprocess.check_output([d/'program']).decode().strip()
   if step>=2:
    rows[count,mode].append(float(re.search(r'^phase codegen: (\d+(?:\.\d+)?) ms$',result.stderr,re.M)[1]))
    wall[count,mode].append(round(elapsed,2));outputs[count,mode].append(o); hits[count,mode].append(result.stderr.count('unit-ir hit '))
 for mode in ['main','off','on']:
  k=count,mode; assert outputs[k]==outputs[count,'main']
  print(k, 'codegen',rows[k], 'median',statistics.median(rows[k]),'wall',wall[k],'median',statistics.median(wall[k]),'hits',hits[k], 'output:', outputs[k],flush=True)
