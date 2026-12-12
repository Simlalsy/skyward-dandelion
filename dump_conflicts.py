import io, subprocess
files = subprocess.run(['git','diff','--name-only','--diff-filter=U'], capture_output=True, text=True).stdout.split()
skip = {'README.md','README.zh-CN.md'}
for f in files:
    if f in skip: continue
    lines = io.open(f, encoding='utf-8').read().split('\n')
    i=0
    while i < len(lines):
        if lines[i].startswith('<<<<<<< '):
            start=i+1
            j=i+1; ours=[]; theirs=[]; cur=ours
            while j < len(lines) and not lines[j].startswith('>>>>>>> '):
                if lines[j].startswith('======='): cur=theirs
                elif lines[j].startswith('||||||| '): cur=None
                elif cur is not None: cur.append(lines[j])
                j+=1
            print(f'===== {f} L{start}')
            print('--- OURS ---'); print('\n'.join(ours))
            print('--- THEIRS ---'); print('\n'.join(theirs))
            i=j
        i+=1
