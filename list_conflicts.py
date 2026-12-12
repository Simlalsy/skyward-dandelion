import io, subprocess, re
files = subprocess.run(['git','diff','--name-only','--diff-filter=U'], capture_output=True, text=True).stdout.split()
for f in files:
    try:
        lines = io.open(f, encoding='utf-8').read().split('\n')
    except Exception as e:
        print(f, 'ERR', e); continue
    blocks=[]
    i=0
    while i < len(lines):
        if lines[i].startswith('<<<<<<< '):
            start=i
            theirs=[]; ours=[]
            i+=1
            cur=ours
            while i < len(lines) and not lines[i].startswith('>>>>>>> '):
                if lines[i].startswith('======='):
                    cur=theirs
                elif lines[i].startswith('||||||| '):
                    cur=None
                elif cur is not None:
                    cur.append(lines[i])
                i+=1
            blocks.append((start+1, len(ours), len(theirs), cur))
        i+=1
    print(f'--- {f}: {len(blocks)} blocks')
    for (ln, no, nt, cur) in blocks:
        print(f'   L{ln}: ours {no} lines, theirs {nt} lines')
