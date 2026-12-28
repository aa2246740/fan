# fan bundled display fonts

These are small, static, offline subsets for the native fan popover. They
are not installed in the operating system. The popover loads them lazily by bundle URL with CoreText. No font registration is needed.

| File | PostScript name | Weight | Intended use |
| --- | --- | --- | --- |
| `FanBarGeist-Light.ttf` | `FanBarGeist-Light` | 300 | Large temperature numeral |
| `FanBarGeist-Medium.ttf` | `FanBarGeist-Medium` | 500 | RPM and small numeric labels |
| `FanBarNotoSansSC-Regular.ttf` | `FanBarNotoSansSC-Regular` | 400 | Chinese labels and status text |
| `FanBarNotoSansSC-Medium.ttf` | `FanBarNotoSansSC-Medium` | 500 | Selected controls and Chinese emphasis |

The Geist subsets retain the OpenType `tnum` feature. The native text
attributes should explicitly enable tabular figures for all changing numbers.
The Noto Sans SC digits are already equal-width in these static instances.

## Glyph coverage

All four files contain the common ASCII UI characters and digits used by the
popover. The two Noto Sans SC files additionally contain:

```
自动酷冷自定快降更凉更静连接中仅监控不可用离线已断开无读数重试等待
系统接管未响应写入失败已停用温度风扇转速状态当前目标静凉巡航高温过热恢复设置
```

Do not use these subsets as a general-purpose Chinese fallback. Add a glyph,
rebuild both Noto subsets, and extend this document before adding new UI copy.

## Source, licence, and reproducibility

| Family | Upstream | Source used | Licence |
| --- | --- | --- | --- |
| Geist | [vercel/geist-font v1.10.0](https://github.com/vercel/geist-font/releases/tag/v1.10.0) | `Geist-Light.ttf`, `Geist-Medium.ttf` from `geist-font-v1.10.0.zip` | SIL Open Font License 1.1, [Geist-OFL.txt](Geist-OFL.txt) |
| Noto Sans SC | [google/fonts `ofl/notosanssc`](https://github.com/google/fonts/tree/main/ofl/notosanssc) | `NotoSansSC[wght].ttf`, instantiated at 400 and 500 | SIL Open Font License 1.1, [NotoSansSC-OFL.txt](NotoSansSC-OFL.txt) |

Built on 2026-12-27 with FontTools 4.69.1. Added 定 (U+5B9A) from the same fixed-weight Noto inputs on 2026-12-28. The input fonts were instantiated
to fixed weights, subset to the coverage listed above, and renamed internally
to the `FanBar …` families. This avoids collision with a separately installed
font and keeps the modified-font names distinct. `Geist-OFL.txt` declares no
Reserved Font Name. `NotoSansSC-OFL.txt` declares `Source` as a Reserved Font
Name, which is not used by these renamed subset fonts.

SHA-256:

```
d6cf890b347ec094e88f8c239742735b8d71f4ea0fde10886e7b5b251988b648  FanBarGeist-Light.ttf
19daf31887135430d63e3fe6e03930c0480eef1655cd295ab811e6063f1910f9  FanBarGeist-Medium.ttf
cada43405e50d17d177ebcfe31a3dbb48f811baa68d955b3ef9d58aaa8eba43c  FanBarNotoSansSC-Medium.ttf
fc498342953499e568599a31c0761dbeb2e386b6df2a9431179513f231f02309  FanBarNotoSansSC-Regular.ttf
```
