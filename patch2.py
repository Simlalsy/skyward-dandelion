import io
p='crates/skyward/src/ui.rs'
s=io.open(p,encoding='utf-8').read()
s=s.replace('    surface: Display,','    surface: KmsSurface,')
s=s.replace('let mut surface = Display::open()?;','let mut surface = KmsSurface::open("/dev/dri/card0")?;')
io.open(p,'w',encoding='utf-8',newline='').write(s)
print('patched ui.rs')
