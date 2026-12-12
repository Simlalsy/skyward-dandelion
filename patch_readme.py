import io
p='README.md'
s=io.open(p,encoding='utf-8').read()
subs=[]
subs.append(("Rust from scratch.\n\nThe same image",
"Rust from scratch. It runs the kernel of the installed system's boot partition, so it opens the data\nthat system encrypted; see [?48](docs/dandelion.md#48-the-recovery-runs-the-kernel-the-system-runs).\n\nThe same image"))
subs.append(("Verified on the author's Redmi 9A (M2006C3LI) running crDroid on Android 16 (the\n`crDroidAndroid-16.0-?-blossom-v12.0` build), with `f2fs` userdata encrypted by FBE v1. The\nrecovery itself is built on the phone's stock Android 11 image.",
"Verified on the author's Redmi 9A (M2006C3LI) running aospa_blossom on Android 17, with `f2fs`\nuserdata encrypted by FBE v1. The recovery is built on that system's own boot kernel, so the data it\nencrypted opens; the kernel travels in the recovery image ([?48](docs/dandelion.md#48-the-recovery-runs-the-kernel-the-system-runs))."))
subs.append(("| Touch screen, tap-to-wake, Chinese UI | 15 languages; touch read from `/dev/input/event2` |\n| Scrolling without tearing | frames are drawn into a framebuffer page the panel is not showing and panned on afterwards; `fb0/pan` cycles 0,0 ? 0,1600 ? 0,3200 (r16) |",
"| Touch screen, tap-to-wake, Chinese UI | 15 languages; touch read from the panel's own event node (its number follows the kernel: `event2` on the stock kernel, `event3` on the system's) |\n| Scrolling without tearing | the pages are presented through DRM atomic commits (upstream 0.6.0's surface); the legacy `fb0` is no longer written, so a screenshot has to come from the display path |"))
subs.append(("[kirklin/skyward](https://github.com/kirklin/skyward).\n\n## Known limits",
"[kirklin/skyward](https://github.com/kirklin/skyward).\n\nThe tree follows upstream **0.6.0**: text editing (undo, selection, find and replace, line numbers),\nthe file manager's multi-select and new folders, named backups with notes, the adb switch in the\nsettings, log export, resumable updates, the WLAN memory and network time, and the brightness curve.\n\n## Known limits"))
subs.append(("The port's changes are released under the same **GPL-3.0** licence ? see [LICENSE](LICENSE) and\n[NOTICE](NOTICE).",
"The port and the upstream project are released under the **AGPL-3.0-or-later** licence ? see\n[LICENSE](LICENSE) and [NOTICE](NOTICE)."))
for old,new in subs:
    if old not in s:
        print('MISS:', old[:60].replace('\n','\\n'))
    else:
        s=s.replace(old,new)
io.open(p,'w',encoding='utf-8',newline='').write(s)
print('done')
