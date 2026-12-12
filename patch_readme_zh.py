import io
p='README.zh-CN.md'
s=io.open(p,encoding='utf-8').read()
a="recovery。\n\n同一个镜像"
b="recovery。它跑已安装系统 boot 分区里的内核，因此能解开那套系统加密的数据；内核随 recovery 镜像走（[§48](docs/dandelion.zh-CN.md#48-recovery-跑的内核就是系统跑的那个)）。\n\n同一个镜像"
if a in s: s=s.replace(a,b); print('intro ok')
else: print('intro MISS')
c="[kirklin/skyward](https://github.com/kirklin/skyward)。\n\n## 已知限制"
d="[kirklin/skyward](https://github.com/kirklin/skyward)。\n\n本仓库已跟上上游 **0.6.0**：文本编辑（撤销、选区、查找替换、行号）、文件管理多选与新建文件夹、带名称与备注的备份、设置里的 adb 开关、日志导出、断网续传、WLAN 记忆与网络对时、亮度曲线。\n\n## 已知限制"
if c in s: s=s.replace(c,d); print('upstream ok')
else: print('upstream MISS')
e="移植改动同样以 **GPL-3.0** 发布，见 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。"
f="移植与上游项目均以 **AGPL-3.0-or-later** 发布，见 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。"
if e in s: s=s.replace(e,f); print('license ok')
else: print('license MISS')
io.open(p,'w',encoding='utf-8',newline='').write(s)
