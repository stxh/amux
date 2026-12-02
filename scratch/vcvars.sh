# Load the MSVC developer environment (agents.md: cc-rs needs windows.h) and run cargo.
if [ ! -f scratch/vcvars.env ]; then
  cmd //c '"d:\Program Files\Microsoft Visual Studio\18\Community\VC\Auxiliary\Build\vcvars64.bat" >/dev/null 2>&1 && set' > scratch/vcvars.env
fi
python - <<'PY' > scratch/vcvars.exports
import re
seen={}
for line in open('scratch/vcvars.env', encoding='utf-16-le', errors='ignore'):
    m=re.match(r'([^=]+)=(.*)', line.rstrip('\r\n'))
    if m: seen[m.group(1)]=m.group(2)
for k,v in seen.items():
    print("export %s=%r" % (k, v))
PY
. scratch/vcvars.exports
