#!/bin/sh
# Compile once; building Carrot does not need a sysroot, compiler-rt or a C compiler.
set -eu
cd "$(dirname "$0")"
LC_ALL=C "${CARROT_CLANG:-clang}" --target=x86_64-unknown-linux-gnu -std=c17 -ffreestanding \
  -fno-builtin -fno-ident -fvisibility=hidden -O2 -Wall -Wextra -Werror \
  -S -emit-llvm cache.c -o cache.ll
# The host-side key ABI is substituted from the actual Carrot target. Do not retain optimization
# attributes from the x86-64 build host when lowering this same pointer-width IR to AArch64.
python3 - <<'PY'
import re
from pathlib import Path
p = Path("cache.ll")
s = re.sub(r' "(?:target-cpu|target-features|tune-cpu)"="[^"]*"', '', p.read_text())
p.write_text(''.join(line for line in s.splitlines(keepends=True)
                     if not (line.startswith(('target triple', 'target datalayout', '!llvm.module.flags')) or
                             line.startswith('declare') and '@carrot_cache_' in line)))
PY
