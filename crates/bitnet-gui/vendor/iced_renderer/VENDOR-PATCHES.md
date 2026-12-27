# Vendor patches — `iced_renderer` (Vello CPU adapter)

本文件记录仓库内 vendor 化渲染器相对上游 iced `bb97596` + Vello PR #3306 的补丁。

## 2026-12-16 — 窗体外轮廓

窗口根图层通过 `set_window_radius` 指定逻辑半径，默认值为零。Vello 在最后一次投影之后对四个角做对称的亚像素覆盖率积分。Win32 与 X11 的显示缓冲使用预乘透明度，RGBA 截图使用独立透明度。相交的局部更新范围只处理一次，范围外的保留像素维持原值。物理半径变化会使历史帧失效。

## 2026-11-27 — 滚动视口的文字裁剪

图层记录阶段已将视口存为窗口逻辑坐标，文字图元的裁剪区仍带内容坐标。绘制时只对图层边界应用设备缩放，对文字边界应用完整图元变换，然后在物理像素坐标中求交。Raw 文字使用调用方提供的裁剪区。新增像素回归检查位于首屏下方的文字在滚入视口后可见，并验证相同文字不会画出视口。

## 2026-11-26 — `Text::Editor` 在保留层重绘中丢失（text_input 值不可见）

### 现象

- 「软件设置 → 连接检测」四个数字输入框（60 / 300 / 300 / 5）在 iced-mcp 截图与所有验收截图里始终是空框；
  空框仍可聚焦、可键入，状态栏也会变成「有未保存修改」。
- 同一帧内的 `Text::Paragraph` / `Text::Cached` 文本正常显示。
- 真实窗口（`PrintWindow` + `PW_RENDERFULLCONTENT` 抓取）在**关掉本补丁的同一构建里同样是空框**：
  所以这是用户可见的缺陷，不是截图工具假象（主代理复核，证据见 `workspace/bitnet-merge-20261125/acceptance/shots/compare-window.png` 的前后对比）。
- 录制进图层后，在 `draw()` 内对着 editor 图元画任何实色方块都不出像素；对 paragraph/Cached 图元则正常。
  这也是最容易误判成「字形位图为空 / clip 失效」的地方。

### 根因

不是字形、不是 clip、不是 paint、也不是 `run.line_y` 重复叠加，而是**保留图层里只存了 `editor::Weak` 这一条弱引用**：

1. `iced_graphics::Text::Editor` 只保存 `editor.downgrade()`（`Weak`），真正的排版数据在 widget 里。
2. iced 的 `Editor` 每次 `update()`（`with_internal_mut`）都会 `Arc::try_unwrap` + `Arc::new`，
   即**每帧换一个新的 `Arc`**；`text_input` 会在每个事件里更新 editor。
3. `Compositor::screenshot`（iced-mcp 截图走这条路）不重新跑 UI，而是拿**上一帧录制下来的图层**再渲染一遍：
   ```rust
   fn screenshot(renderer, viewport, background_color) -> Vec<u8> { renderer.draw(&mut vello, ...) }
   ```
   此时 `Weak::upgrade()` 已经失败 → `draw_editor` 直接 `return` → editor 图元一个像素都不画。
   实测日志：`layers=2 texts=40 editors=4 alive=0`。
4. 同一机制也解释了「在 `draw()` 里画实色方块也看不到」：`draw()` 根本没被进入，
   并不是 clip/transform 把方块裁掉了；方块在 `mod.rs` 的 `Text::Editor` 分支里（`draw_editor` 之前）画就能看到。

窗口路径之所以也受影响：present 与 UI 绘制同样不是每帧都重新跑完整 UI，一旦这一帧是从保留图层重绘，
`Weak` 就可能已经失效；只有「同一帧内刚记完就画」时才恰好正常，这也是它表现为
「有时有值、有时空框」的原因。

### 改动点

- `src/vello/text.rs`
  - 新增 `EditorSnapshot`：录制图元时把 `buffer.layout_runs()` 的 `line_y` 与 `LayoutGlyph` 拷贝下来，
    连同 `buffer.scroll()`。绘制改为直接遍历快照，不再 `upgrade()`。
    快照只是「同一帧的排版结果」，不是用 paragraph 冒充 editor：仍然走 editor 的 buffer 排版、字形缓存与绘制循环。
  - 抽出 `draw_glyphs()`，paragraph / cached / raw / editor 四条路径共用同一段字形绘制代码，
    保证 `glyph.physical(...)` + `run.line_y` 的纵向位置只有一处实现（`physical.y - placement.top + line_y`，与 cosmic-text 官方 swash 示例一致）。
  - 字形缓存键由 `[r, g, b]` 扩到 `[r, g, b, a]`：此前同一字形在 alpha 不同时复用同一个位图，半透明文字会拿到不透明位图。
  - `SwashContent::SubpixelMask` 不再静默丢弃：把三通道亚像素覆盖率取平均当作灰度覆盖率绘制（近似，见已知限制）。
  - 去掉未被使用的 `_opacity`（alpha 已在生成位图时混合）与相关 TODO 注释。
- `src/vello/layer.rs`
  - `Layer::text` 由 `Vec<Item<Text>>` 变为 `Vec<Item<TextPrimitive>>`，`TextPrimitive { text, editor: Option<Arc<EditorSnapshot>> }`。
  - `draw_editor` 在录制时就地生成快照。
  - `TextPrimitive` 的 `PartialEq` 对 editor 改为比较位置/颜色/clip/transformation + 快照内容（不再依赖每帧都变的 `Weak`），
    damage 仍能精确覆盖「值改变」的情况，同时避免「每帧都脏」。
- `src/vello/mod.rs`
  - `Text::Editor` 分支改用 `primitive.editor` 快照绘制。
  - 新增确定性渲染测试 `mod text_ink`（见下）。

### 验证方式

```text
cargo test --locked -p iced_renderer --lib
```

新增/相关测试：

| 测试 | 断言 |
| --- | --- |
| `text_ink::editor_text_produces_pixels` | 单帧渲染 editor，文本框区域有字形像素 |
| `text_ink::editor_text_survives_a_dropped_widget` | **回归测试**：录制后丢弃 `Editor`（等价于截图时弱引用已失效）仍必须出像素。修复前失败：`editor text disappeared once the widget was dropped` |
| `text_ink::editor_text_stays_inside_its_line_box` | 字形墨迹落在 `line_height` 行框内，锁死纵向 `line_y` 叠加 |
| `text_ink::paragraph_text_produces_pixels` | 对照组：paragraph 路径仍出像素 |
| `text_ink::translucent_text_is_translucent` | 同一字形先不透明再 50% alpha 绘制，后者最暗值落在 110–145（约 127），锁死缓存键 alpha 维度 |
| `text_ink::editor_damage_tracks_content` | 同值重建不产生 damage；值改变必须覆盖 editor 区域 |

真机复核：`workspace/bitnet-merge-20261125/acceptance/typecheck.py` 截图
（`shots/typecheck.png`）中四个输入框已显示数值；`PrintWindow` 抓取的窗口像素与该截图一致。

### 已知限制

- ~~`Text::Paragraph` 与 `Text::Raw` 仍然在绘制时 `upgrade()` 弱引用~~ → **已在第二轮修复**（见下一节「同类弱引用缺陷」）。
  当时「未被发现出问题」的理由（paragraph 只在内容变化时才被替换）无法成立：只要这一帧是从保留图层重绘，`Weak` 就可能已失效。
- `LayoutGlyph` 快照每帧拷贝一次可见字形（文本输入框只有个位数字形，成本可忽略）；超长文本编辑器会有额外的每帧分配。
  第二轮把同样的快照用到了 paragraph / raw，因此每帧对所有文本各拷一次可见字形。
- `SubpixelMask` 采用三通道平均的灰度近似，不是真正的亚像素渲染；本机字体路径实测全部是 `SwashContent::Mask`。
- 半透明文字的 alpha 在生成字形位图时混合（不再走 `ImageSampler::with_alpha`），因此同一字形不同 alpha 需要各自的缓存项。
- caret / selection 由 iced 侧 `core::text::editor::State::draw` 以 quad 形式绘制，本补丁未改动；它们依赖的图层 quad 路径不变。

## 2026-11-26 — 第二轮：连带渲染缺陷审计（弱引用同类缺陷、坐标空间、逐项核对）

范围：`src/vello/**` 与新增测试模块 `src/vello/render_audit.rs`（`#[cfg(test)] mod render_audit;`）。
未触碰 `crates/bitnet-gui/src/views.rs`、`src/views/*.rs`、`src/design.rs`。无新增依赖，默认后端仍是 `vello-cpu`。

第一轮的 `EditorSnapshot` 在本轮泛化为 `TextSnapshot`（同一类型现在服务 paragraph / editor / raw 三条路径）。

### 1. P1 修复：`Text::Paragraph` / `Text::Raw` 在绘制时 `upgrade()` 弱引用

`text::Pipeline::draw_paragraph` 与 `mod.rs` 的 `Text::Raw` 分支此前与 editor 是同一类缺陷：
录制进图层时只留 `paragraph::Weak` / `Weak<cosmic_text::Buffer>`，真正排版数据在 widget 里。
只要这一帧不是「刚记完就画」（`Compositor::screenshot`、present 复用保留图层），`upgrade()` 失败 → 整段文字一个像素都不画。

改动：

- `src/vello/text.rs`
  - `EditorSnapshot` → `TextSnapshot`，新增 `size: (Option<f32>, Option<f32>)`（raw 的裁剪框需要 `Buffer::size()`）；
    `new(buffer)` 在录制时就拷贝 `layout_runs()` 的 `line_y` 与 `LayoutGlyph` 和 `scroll()`。
  - `draw_paragraph` / `draw_editor` / `draw_raw` 合并为 `draw_snapshot`：三条路径共用同一段字形绘制（`draw_glyphs`），
    不再有任何 `upgrade()`；`draw`（活 buffer 版本）只留给 `Text::Cached` 的文本缓存。
  - 快照保留 `LayoutGlyph` 原样（含 `color_opt`、`font_id`、`font_size`），不是「raw 转成 cached 字符串」，字体/字号/换行/对齐/省略号都由 cosmic-text 排版结果携带。
- `src/vello/layer.rs`
  - `TextPrimitive { text, glyphs: Option<Arc<TextSnapshot>> }`（原字段 `editor` 改名并通用化）。
  - `draw_paragraph` / `draw_editor` 录制时就地生成快照；`draw_text_raw` 在录制时 `upgrade()` 一次生成快照（
    若录制时 buffer 已死则没有快照，绘制时跳过该图元而不是整层中断）。
  - `TextPrimitive::eq` 对 editor 仍比较快照内容，damage 语义不变。
- `src/vello/mod.rs`
  - `Text::Paragraph` / `Text::Editor` / `Text::Raw` 三个分支都改为 `self.text.draw_snapshot(...)`。
  - 新增 `impl graphics::text::Renderer for Renderer { fill_raw }`：此前 vello 后端**没有**实现该 trait（tiny_skia / wgpu 都有），
    `Layer::draw_text_raw` 实际不可达；补上后 raw 文本才走得到，也才能被测试覆盖。

回归测试（修复前逐条失败，原文摘录）：

```text
test vello::render_audit::paragraph_text_survives_a_dropped_widget ... FAILED
  panicked at src/vello/render_audit.rs:
  paragraph text disappeared once the widget was dropped

test vello::render_audit::raw_text_survives_a_dropped_buffer ... FAILED
  panicked at src/vello/render_audit.rs:
  raw text disappeared once its buffer was dropped

test vello::render_audit::a_dead_raw_text_does_not_hide_later_text ... FAILED
  panicked at src/vello/render_audit.rs:
  a dead raw text aborted the rest of the layer

test vello::render_audit::paragraph_and_raw_both_survive_their_owners ... FAILED
  assertion `left == right` failed: a retained layer lost one of its text primitives
    left: (false, false)
   right: (true, true)

test result: FAILED. 27 passed; 6 failed; 0 ignored; 0 measured; 0 filtered out
```

修复后：

```text
test result: ok. 38 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

其中 `paragraph_text_survives_a_dropped_widget` / `raw_text_survives_a_dropped_buffer` 就是任务要求的「录制后丢弃 widget 仍有像素」两条；
`raw_text_keeps_its_own_colours` 额外锁死「快照保留 raw 自身字形颜色」（用 `Attrs::color` 染成红色的 raw，输出像素必须是红色）。

### 2. 修复：`Text::Raw` 分支的 `return` 会吞掉整层

`Text::Raw` 升级失败用的是 `return`（退出整个 `Renderer::draw`），不是 `continue`：一个失效的 raw 图元会让同一层里**其后所有**图元一并不画。
改为快照路径后该分支不再有提前返回；`a_dead_raw_text_does_not_hide_later_text` 锁死这一点（修复前：同一层后面的 paragraph 也无像素）。

对比 upstream：`iced_tiny_skia` 的 `return` 位于「每图元一个函数」的作用域内，vello 这段是写在 `draw` 主循环里，语义不同。

### 3. 修复：无界图层（`Rectangle::INFINITE`）生成 NaN clip path

`Layer::default()` 的 `bounds` 是 `Rectangle::INFINITE`。`draw()` 每层都做
`push_clip_path(into_rect(layer.bounds).to_path(ACCURACY))`，而 `-inf + inf = NaN`，
于是得到一个 NaN 角的 clip path，整层一个像素都不出（quad、文本一起消失）。

修复：只有当 `layer.bounds` 四个分量都有限时才 push 该层 clip，否则不 push（本来也就没有可裁的范围）。

回归测试（修复前失败）：

```text
test vello::render_audit::an_unbounded_layer_still_draws ... FAILED
  an unbounded layer produced no pixels

test vello::render_audit::cached_text_in_an_unbounded_layer_still_draws ... FAILED
  cached text produced no pixels in an unbounded layer
```

### 4. 修复：四条文本路径对 `layer.bounds` 的交集处理不统一

原先只有 `Text::Cached` 做 `intersection(&layer.bounds)`，其余三条直接 push 自己的 clip；在无界图层上这正好是
`inf` 矩形 → 又一个 NaN clip（与第 3 项叠加）。现在四条路径统一走 `physical_clip(clip_bounds, transformation, layer_bounds)`：

- 图元 clip 先乘变换到物理像素；
- 图层有限时与其交集，交集为空 → `Clip::Empty` → 跳过绘制（与原先 `Cached` 的 `else { continue }` 一致）；
- 结果仍非有限 → `Clip::Unbounded` → 不 push clip（交给图层 clip）；
- 否则 `Clip::Bounded` → push → 绘制 → pop（`with_clip`）。

`text_is_clipped_at_its_layer_bounds` 锁死「宽 clip 的 paragraph / cached text 不会画出图层之外」。

### 5. 修复：geometry 渐变填充是 `todo!()` panic

`geometry.rs::into_paint` 旧实现对 `Style::Gradient` 留了 `todo!()`（连同整段 tiny_skia 注释代码）。canvas 里 `fill(path, Gradient::Linear(..))`
会直接 panic（不是静默丢弃）。已按 `graphics::gradient::Linear { start, end, stops }` 实现：起点/终点经 frame 变换后作为
`peniko::GradientKind::Linear`，stops 按 `into_background` 的同样方式转成 `ColorStops`；同时删掉那段死注释。
`geometry_gradient_fills_are_drawn` 锁死「不 panic 且左右端点颜色分别是白/蓝」。

### 6. 审计项逐条结论

| # | 审计项 | 结论 | 证据 |
| --- | --- | --- | --- |
| 1 | geometry 图元坐标空间（`push_clip_path(clip_bounds*scale)` + `set_transform(scale.pre_translate(clip_bounds.xy))`） | **未改动，实测无双重偏移/未被裁** | `geometry_primitives_are_drawn_at_their_recorded_position`：local (0,0)-(10,10) 在 `translate(40,20)` 下墨迹边界恰为 (40,20,10,10)，不是原点也不是 (80,40)；`geometry_primitives_respect_a_nested_clip`：外层 clip (0,0,60,40) 把 40x40 填充裁成 (40,20,20,20)；`geometry_respects_the_device_scale_factor`：scale=2 时墨迹为 (80,40,20,20)（若用 `then_translate` 会落在 (40,20)），锁死 `pre_translate` 的合成顺序 |
| 2 | layer 裁剪与 `Rectangle::INFINITE` | **修（第 3、4 项）** | 见上，两条 unbounded 测试 |
| 3 | 半透明 / 混合（quad background alpha、border.color alpha、渐变 stop alpha；`border.width==0` / `color.a==0` 跳过） | **未改动，行为正确** | `translucent_quads_and_borders_blend`（50% 黑 quad 落在 110–145，叠 50% 黑边框更暗）；`invisible_borders_are_skipped`（透明边框 3px、零宽边框均 0 个红色像素）；`gradient_stops_blend_their_alpha`（透明→不透明 stop，一端 >240 一端 <15） |
| 4 | 圆角与描边（各角半径不一致、`shrink(width/2)` 亚像素居中、`blur_radius` 与 `SHADOW_EXTENT` 一致性） | **未改动，行为正确** | `asymmetric_border_radii_are_honoured`（tl=12 角为背景色、其余角为填充色）；`a_one_pixel_border_is_centred_on_the_edge`（1px 边框恰好只占列 20，列 19 是背景、列 21 是填充）；`shadow_damage_covers_all_shadow_ink`（vello_cpu 源码 `render.rs:410 kernel_size = 2.5 * std_dev`，`SHADOW_EXTENT=2.5` 与 `blur_radius` 作为 std_dev 传入一致；测试断言阴影所有落在 quad 外的像素都被 `Layer::damage` 覆盖，覆盖不到即失败） |
| 5 | image / svg（缩放、圆角裁剪、clip_bounds；feature 关闭时是否只是跳过） | **未改动；本构建不编译这两条路径** | `cargo rustc -p iced_renderer --lib -- --print cfg` 实测只启用 `feature="geometry" / "tiny-skia" / "vello-cpu"`，没有 `image` / `svg`；`mod.rs` 的 `#[cfg(not(feature="image"))] Image::Raster { .. } => {}`（同理 Vector）只是跳过、不画错内容。**因此本轮没有、也无法用 2x2 真图做像素验证**（启用这两个 feature 需要引入 lock 中不存在、本机也未缓存的 `resvg`/`image` 依赖，超出「不加依赖」约束）。这条路径的代码（`raster.rs` / `vector.rs`）本轮未改，保持原状 |
| 6 | caret / selection | **未改动，行为正确** | `a_focused_editor_shows_its_selection`：`State::draw` + `Selection::Range` 后选区矩形内 >50% 像素是选区色（蓝色），且左上角不是背景色；`a_focused_editor_shows_its_caret`：刚聚焦（`is_cursor_visible()==true`）时光标列像素 <100（深色）。两者都走 quad + 图层 clip，即第 3/4 项的路径 |
| 7 | 静默丢弃分支 | 见下表 | 全量枚举 `vello/**` 的 `continue` / `return` / `else` |

### 7. 静默丢弃清单（第 7 项）

| 位置 | 分支 | 结论 |
| --- | --- | --- |
| `mod.rs` geometry group | `let Some(clip_bounds) = group.clip_bounds().intersection(&layer.bounds) else { continue }` | 可丢：clip 与图层无交集 ⇒ 本来不可见 |
| `mod.rs` 三条文本路径 | `let Some(snapshot) = &primitive.glyphs else { continue }` | 可丢：只有「录制时 buffer 已死」的 raw 会没有快照（无处可取排版数据）；不再中断整层。paragraph / editor 录制必然带快照 |
| `mod.rs` 四条文本路径 | `physical_clip` 为 `Clip::Empty` | 可丢：与图层无交集 |
| `text.rs` `GlyphCache::allocate` | `swash.get_image_uncached(...)?` 返回 None、或位图宽高为 0 | 可丢：空格/零尺寸字形 |
| `raster.rs` `Pipeline::draw` | `let Ok(pixmap) = cache.allocate(..) else { return }` | 可丢：图片加载失败（返回 `raster::Error` 给上层）；本构建不编译该模块 |
| `vector.rs` `Pipeline::draw` / `Cache::draw` / `Cache::load` | 尺寸为 0、解析失败 → None | 可丢：SVG 无效；`resvg::render` 的 panic 已被 `catch_unwind` 兜住并 `log::warn`；本构建不编译该模块 |
| `geometry.rs::into_paint` 渐变 | 原为 `todo!()` | **必修（第 5 项）**：是 panic 而不是丢弃 |
| `mod.rs` `Text::Raw` 升级失败 | 原为 `return` | **必修（第 2 项）**：会吞掉整层 |
| `mod.rs` `mesh::Renderer` | `log::warn!("does not support drawing meshes")` | 可丢（带日志）：vello 后端不支持 mesh；本 GUI 不使用 mesh |

### 8. 门禁

```text
$ cargo fmt --all -- --check
fmt exit=0

$ cargo clippy --locked --workspace --all-targets -- -D warnings
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 7.21s

$ cargo clippy --locked -p iced_renderer --all-targets -- -D warnings
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.97s

$ cargo test --locked --workspace
每个 test target 均 `test result: ok`，0 failed：
bitnet_core 14、bitnet_gateway lib 3 + `tests/gateway.rs` 24、bitnet_gui 38、bitnet_platform 12、
bitnet_runtime 88、bitengine 1、bitmaint 3、bitnet_tui 1、bitnet_web 2、iced_mcp 19、iced_mcp_protocol 7
（其余 target 为 0 个测试）。iced_mcp 的 Doc-tests 有 4 个 ignored（该 crate 自带的文档示例，本轮未触碰）。

$ cargo test --locked -p iced_renderer --lib
test result: ok. 38 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.33s
```

`iced_renderer` 是 `exclude`d 的 vendor crate，`cargo fmt --all` / `cargo clippy --workspace` 不覆盖它，
因此额外对它单独跑了 `cargo fmt --manifest-path ... -- --check`（exit 0）与上面的 `clippy -p iced_renderer`。

### 9. 真机回归（`acceptance/visual-qa.py`，49 张）

运行结果：`done: 49 entries`，`shots/` 下 49 个 PNG。按 SHA256 去重后是 **25 个不同画面**，全部逐一目视核对。

结论：**没有任何一张出现文字缺失、图元错位或整块空白。**

- 文本：标题、标签、数值、占位符、英文/中文/浅色/深色四种组合都完整。
  第一轮修的四个数字输入框（`23-settings-checks-advanced.png` 的 60/300/300/5、`32-health-editor-close.png`）都有值。
- canvas（geometry）图元：`09-account-add.png`、`19-login-dialog.png` 的密码框眼睛图标落在输入框右端，
  `09/31` 的删除按钮垃圾桶图标位置正确 —— 即第 6.1 项「坐标空间无缺陷」在真机上的对照。
- 按钮、开关、徽标、表格行、对话框遮罩均无错位。

11 个 scene 步骤报「找不到某个文本节点」，逐个核对后**都不是渲染问题**（像素里文字都在），是脚本与当前视图/CLI 不一致：

| 失败步骤 | 原因（实测） |
| --- | --- |
| `02/36-ipv6-detail`「IPv6 status badge missing」 | 脚本假设徽标 `x > 900`；当前 IPv6 行的徽标在 x≈340（视图改版） |
| `03/36b` 「找不到 关闭/Close」 | 上一条的连带（弹窗没打开） |
| `05-statistics`「找不到 统计」 | 「统计」标签只在高级模式下出现（基础模式截图里确实没有该标签） |
| `14/15/16/18`「找不到 连接检测 / 网络信任 / 日志 / 导入与导出」 | 同上：这些标签在高级模式（scene 22 `enable_advanced` 之后）才有，scene 22/23 本身是成功的 |
| `30-confirm-maintenance-cancel`「找不到 取消」 | scene 29 的按钮处于 disabled，弹窗根本没打开 |
| 每张 `*__error` 截图 | 失败后补拍，与上一张同画面（哈希相同） |

另外脚本开头 4 条 `bitctl` 都失败（`rc=2/6`），实测原因是 CLI 契约变更：
`bitctl account add` 现在要求 `--password-stdin`（报错原文「请使用交互终端或 --password-stdin，不接受命令行密码参数 (InvalidInput)」），
所以脚本注入的两个账号没有建成（页面上只有仿真数据自带的 `demo` 账号）。这是脚本/CLI 的事，不在本渲染器修复范围。

### 10. 已知遗留

- `image` / `svg` 两条路径在本构建中不编译（feature 关闭），本轮**没有**做像素级验证（原因见第 6 项第 5 行）；
  其着色通道顺序（`raster.rs` 不交换 R/B、`vector.rs` 交换）只有在启用 feature 后才能判定，本轮未改动这两处。
- paragraph / raw 现在每帧各拷贝一次可见字形（`TextSnapshot`）。当前界面文本量下可忽略；
  若将来有大段密集文本，可考虑复用 `Arc<Paragraph>` 之类「等价保证」替代拷贝。
- `Text::Raw` 的 `PartialEq` 仍是 iced 上游的「永远不相等」，即每帧都会产生 damage（上游 TODO），本轮未改。
- 阴影是 vello 的高斯（σ = `blur_radius`，截断 2.5σ），比 tiny_skia 的 `smoothstep ±blur_radius` 更软更大；damage 已按 2.5σ 覆盖，
  但两者的视觉观感差异本轮未调整（属视觉设计，未在本轮范围内）。
- `SubpixelMask` 仍是三通道平均的灰度近似（第一轮已知限制）。
