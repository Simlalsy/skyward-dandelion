import io
p='crates/skyward-ui/src/app/state.rs'
s=io.open(p,encoding='utf-8').read()
s=s.replace('    pub super_text: String,','    pub super_text: Line,')
s=s.replace('            super_text: String::new(),','            super_text: Line::default(),')
io.open(p,'w',encoding='utf-8',newline='').write(s)
a='crates/skyward-ui/src/app/act.rs'
t=io.open(a,encoding='utf-8').read()
t=t.replace('self.state.super_text = unit.number(self.state.super_mib_now());','self.state.super_text = unit.number(self.state.super_mib_now()).into();')
t=t.replace('            Screen::Decrypt => &mut self.state.code,\n','')
t=t.replace('            Screen::SuperSize => &mut self.state.super_text,','            Screen::SuperSize => &mut self.state.super_text,')
io.open(a,'w',encoding='utf-8',newline='').write(t)
g='crates/skyward-ui/src/pages.rs'
u=io.open(g,encoding='utf-8').read()
u=u.replace('    let (y, caret) = widgets::text_field_with_unit(&mut c, t, f, top, &s.super_text, unit.token());','    let field = widgets::text_field_with_unit(&mut c, t, f, top, &s.super_text, unit.token());\n    let (y, caret) = (field.bottom, field.caret);')
io.open(g,'w',encoding='utf-8',newline='').write(u)
print('patched')
