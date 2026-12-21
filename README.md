# Nrl

[English](#nrl) · [Türkçe](#türkçe) · [Español](#español) · [Русский](#русский) · [中文](#中文) · [日本語](#日本語)

Cascade's native rendering library: a CPU rasterizer, canvas, fonts, flex layout, a retained UI tree and native windows (Windows, macOS, Linux X11 and Wayland, Android) in pure Rust with no outside crates. It also builds for the browser as WebAssembly.

```
cargo check -j 4
cargo check -j 4 --example web --target wasm32-unknown-unknown
```

The browser demo is in `web/` (`index.html`, `nrl.js`) and `examples/web.rs`. `examples/cascade/` holds the Cascade screens that Smear writes with `node ports/cascade/to-nrl.mjs`.

## Differences from HTML and CSS

Three surfaces draw with Nrl and must look and behave the same: the plain HTML/CSS page, Smear (JavaScript on Nrl through the retained tree), and Rust code that calls Nrl directly (`Ui` and `Element`, typed, no JSON). All three share one layout, text and paint code, so the gaps below apply to each of them. Where the tree adds a limit of its own (the JSON prop names, the wasm key path), it is listed as such.

| Gap | HTML/CSS | Smear (tree) | Rust Nrl |
|---|---|---|---|
| Italic, serif, weights other than regular and bold | yes | no | no |
| Mixed inline text spans, text selection, text fields | yes | no | no |
| Transforms, filters, shadows, keyframes | yes | no | no |
| Grid track templates | yes | equal columns only | equal columns only |
| Horizontal scroll | yes | vertical only | vertical only |

These are the gaps that remain:

- Italic: no italic face exists, so `italic` is synthesized by shearing the upright outlines by about 12 degrees. Glyphs without outlines (bitmap-only fonts) stay upright.
- Ellipsis: only with `nowrap`; a wrapping paragraph is never cut.
- Horizontal scroll: boxes scroll vertically only. `scrollLeft` is always 0, and `scrollWidth` is the measured content width.
- Grid: equal columns (`columns`); no track templates such as `200px 1fr` and no auto-fit.
- Not supported: `box-shadow`, `transform`, `filter`, box `opacity`, `position: relative` and `sticky`, `float`, `flex-basis`.
- Fonts: one family plus the mono face. `serif` is drawn as sans. Weights are regular and bold (600 and up); there are no font-family stacks.
- `lineHeight` is a multiplier; negative values are ignored.
- Text: no text selection and no text field in the tree (`input`, `textarea`, `checkbox` are Rust-only); typed text arrives as key events.
- Per-side borders take one colour for all sides; `textAlign: justify` is drawn as left-aligned.
- Smear and HTML `opacity`, `shadow` and `hoverBackground` apply to boxes only, not to text or icons.
- Hit testing follows paint order (z, then child order); a press reaches the nearest listening ancestor only.
- The wasm tree is drawn again on every animation frame.


Sibling repositories: [Smear](../Smear) (reactive UI on top of Nrl) and [LwLaF](../LwLaF) (the app runtime that opens Nrl windows).

License: BSD 3-Clause, see [LICENSE.md](LICENSE.md).

---

## Türkçe

### Nrl

Cascade'in yerel çizim kütüphanesi: CPU rasterleştirici, tuval, yazı tipleri, esnek yerleşim, tutulan bir UI ağacı ve yerel pencereler (Windows, macOS, Linux X11 ve Wayland, Android); tümü dış crate kullanılmadan saf Rust ile yazılmıştır. WebAssembly olarak tarayıcı için de derlenir.

```
cargo check -j 4
cargo check -j 4 --example web --target wasm32-unknown-unknown
```

Tarayıcı demosu `web/` (`index.html`, `nrl.js`) ve `examples/web.rs` içindedir. `examples/cascade/`, Smear'in `node ports/cascade/to-nrl.mjs` komutuyla yazdığı Cascade ekranlarını içerir.

### HTML ve CSS'ten farklar

Üç yüzey Nrl ile çizilir ve aynı görünüp aynı davranmalıdır: düz HTML/CSS sayfası, Smear (tutulan ağaç üzerinden Nrl üzerinde çalışan JavaScript) ve Nrl'yi doğrudan çağıran Rust kodu (`Ui` ve `Element`, tipli, JSON yok). Üçü de tek bir yerleşim, metin ve boyama kodunu paylaşır; bu yüzden aşağıdaki eksiklikler üçü için de geçerlidir. Ağacın kendi ek sınırı olduğu yerlerde (JSON özellik adları, wasm anahtar yolu) bu ayrıca belirtilmiştir.

| Eksik | HTML/CSS | Smear (ağaç) | Rust Nrl |
|---|---|---|---|
| İtalik, serif, normal ve kalın dışındaki ağırlıklar | evet | hayır | hayır |
| Karışık satır içi metin aralıkları, metin seçimi, metin alanları | evet | hayır | hayır |
| Dönüşümler, filtreler, gölgeler, anahtar kareler | evet | hayır | hayır |
| Izgara iz şablonları | evet | yalnızca eşit sütunlar | yalnızca eşit sütunlar |
| Yatay kaydırma | evet | yalnızca dikey | yalnızca dikey |

Kalan eksiklikler şunlardır:

- İtalik: gerçek bir italik yüz yoktur; bu yüzden `italic`, dik konturların yaklaşık 12 derece eğilmesiyle taklit edilir. Yalnızca bitmap olan yazı tiplerinin glifleri dik kalır.
- Üç nokta: yalnızca `nowrap` ile; kaydırılan bir paragraf asla kesilmez.
- Yatay kaydırma: kutular yalnızca dikey kayar. `scrollLeft` her zaman 0'dır, `scrollWidth` ise ölçülen içerik genişliğidir.
- Izgara: eşit sütunlar (`columns`); `200px 1fr` gibi iz şablonları ve auto-fit yoktur.
- Desteklenmeyenler: `box-shadow`, `transform`, `filter`, kutu `opacity`, `position: relative` ve `sticky`, `float`, `flex-basis`.
- Yazı tipleri: bir aile ile mono yüz. `serif`, sans olarak çizilir. Ağırlıklar normal ve kalındır (600 ve üzeri); yazı tipi aile yığınları yoktur.
- `lineHeight` bir çarpandır; negatif değerler yok sayılır.
- Metin: ağaçta metin seçimi ve metin alanı yoktur (`input`, `textarea`, `checkbox` yalnızca Rust'tadır); yazılan metin tuş olayları olarak gelir.
- Kenar başına kenarlıklar tüm kenarlar için tek renk alır; `textAlign: justify` sola hizalı çizilir.
- Smear ve HTML'de `opacity`, `shadow` ve `hoverBackground` yalnızca kutulara uygulanır, metne veya simgelere uygulanmaz.
- Vuruş testi boyama sırasını izler (z, ardından çocuk sırası); bir basış yalnızca en yakın dinleyen atayı alır.
- wasm ağacı her animasyon karesinde yeniden çizilir.


Kardeş depolar: [Smear](../Smear) (Nrl üzerinde reaktif UI) ve [LwLaF](../LwLaF) (Nrl pencerelerini açan uygulama çalışma zamanı).

Lisans: BSD 3-Clause, bkz. [LICENSE.md](LICENSE.md).

---

## Español

### Nrl

La biblioteca de renderizado nativa de Cascade: un rasterizador por CPU, lienzo, fuentes, diseño flex, un árbol de UI retenido y ventanas nativas (Windows, macOS, Linux X11 y Wayland, Android), todo en Rust puro sin crates externos. También se compila para el navegador como WebAssembly.

```
cargo check -j 4
cargo check -j 4 --example web --target wasm32-unknown-unknown
```

La demo del navegador está en `web/` (`index.html`, `nrl.js`) y `examples/web.rs`. `examples/cascade/` contiene las pantallas de Cascade que Smear escribe con `node ports/cascade/to-nrl.mjs`.

### Diferencias con HTML y CSS

Tres superficies se dibujan con Nrl y deben verse y comportarse igual: la página plana de HTML/CSS, Smear (JavaScript sobre Nrl a través del árbol retenido) y el código Rust que llama a Nrl directamente (`Ui` y `Element`, tipado, sin JSON). Las tres comparten un mismo código de diseño, texto y pintado, así que las limitaciones de abajo se aplican a todas. Cuando el árbol añade un límite propio (los nombres de propiedades JSON, la ruta de claves de wasm), se indica como tal.

| Limitación | HTML/CSS | Smear (árbol) | Rust Nrl |
|---|---|---|---|
| Cursiva, serif, pesos distintos de normal y negrita | sí | no | no |
| Tramos de texto en línea mezclados, selección de texto, campos de texto | sí | no | no |
| Transformaciones, filtros, sombras, fotogramas clave | sí | no | no |
| Plantillas de pistas de cuadrícula | sí | solo columnas iguales | solo columnas iguales |
| Desplazamiento horizontal | sí | solo vertical | solo vertical |

Estas son las limitaciones que quedan:

- Cursiva: no existe una variante cursiva, así que `italic` se sintetiza inclinando los contornos verticales unos 12 grados. Los glifos sin contornos (fuentes solo de mapa de bits) se quedan verticales.
- Elipsis: solo con `nowrap`; un párrafo con ajuste de línea nunca se corta.
- Desplazamiento horizontal: las cajas solo se desplazan verticalmente. `scrollLeft` siempre es 0, y `scrollWidth` es el ancho medido del contenido.
- Cuadrícula: columnas iguales (`columns`); no hay plantillas de pistas como `200px 1fr` ni auto-fit.
- No soportado: `box-shadow`, `transform`, `filter`, `opacity` en cajas, `position: relative` y `sticky`, `float`, `flex-basis`.
- Fuentes: una familia más la variante monoespaciada. `serif` se dibuja como sans. Los pesos son normal y negrita (600 y superiores); no hay pilas de familias de fuente.
- `lineHeight` es un multiplicador; los valores negativos se ignoran.
- Texto: sin selección de texto y sin campo de texto en el árbol (`input`, `textarea`, `checkbox` son solo de Rust); el texto escrito llega como eventos de tecla.
- Los bordes por lado usan un solo color para todos los lados; `textAlign: justify` se dibuja alineado a la izquierda.
- `opacity`, `shadow` y `hoverBackground` de Smear y HTML se aplican solo a las cajas, no al texto ni a los iconos.
- La detección de toques sigue el orden de pintado (z, luego orden de hijos); una pulsación llega solo al ancestro escuchador más cercano.
- El árbol wasm se vuelve a dibujar en cada fotograma de animación.


Repositorios hermanos: [Smear](../Smear) (UI reactiva sobre Nrl) y [LwLaF](../LwLaF) (el entorno de ejecución de aplicaciones que abre ventanas de Nrl).

Licencia: BSD 3-Clause, véase [LICENSE.md](LICENSE.md).

---

## Русский

### Nrl

Нативная библиотека отрисовки Cascade: растеризатор на CPU, холст, шрифты, flex-раскладка, сохраняемое дерево UI и нативные окна (Windows, macOS, Linux X11 и Wayland, Android), всё на чистом Rust без внешних крейтов. Также собирается для браузера как WebAssembly.

```
cargo check -j 4
cargo check -j 4 --example web --target wasm32-unknown-unknown
```

Демо для браузера находится в `web/` (`index.html`, `nrl.js`) и `examples/web.rs`. В `examples/cascade/` лежат экраны Cascade, которые Smear записывает командой `node ports/cascade/to-nrl.mjs`.

### Отличия от HTML и CSS

Три поверхности рисуются через Nrl и должны выглядеть и работать одинаково: обычная страница HTML/CSS, Smear (JavaScript поверх Nrl через сохраняемое дерево) и код на Rust, который вызывает Nrl напрямую (`Ui` и `Element`, типизированно, без JSON). Все три используют один и тот же код раскладки, текста и отрисовки, поэтому перечисленные ниже ограничения касаются каждой из них. Если дерево добавляет собственное ограничение (имена свойств JSON, путь к ключу в wasm), это указано отдельно.

| Ограничение | HTML/CSS | Smear (дерево) | Rust Nrl |
|---|---|---|---|
| Курсив, засечки, веса, кроме обычного и жирного | да | нет | нет |
| Смешанные строчные фрагменты текста, выделение текста, текстовые поля | да | нет | нет |
| Трансформации, фильтры, тени, ключевые кадры | да | нет | нет |
| Шаблоны дорожек сетки | да | только равные колонки | только равные колонки |
| Горизонтальная прокрутка | да | только вертикальная | только вертикальная |

Остаются следующие ограничения:

- Курсив: настоящего курсивного начертания нет, поэтому `italic` имитируется наклоном вертикальных контуров примерно на 12 градусов. Глифы без контуров (шрифты только с растровыми изображениями) остаются прямыми.
- Многоточие: только с `nowrap`; переносящийся абзац никогда не обрезается.
- Горизонтальная прокрутка: блоки прокручиваются только по вертикали. `scrollLeft` всегда равен 0, а `scrollWidth` — измеренная ширина содержимого.
- Сетка: равные колонки (`columns`); шаблонов дорожек вроде `200px 1fr` и auto-fit нет.
- Не поддерживаются: `box-shadow`, `transform`, `filter`, `opacity` блока, `position: relative` и `sticky`, `float`, `flex-basis`.
- Шрифты: одно семейство плюс моноширинное начертание. `serif` рисуется как без засечек. Веса — обычный и жирный (600 и выше); стеков семейств шрифтов нет.
- `lineHeight` — множитель; отрицательные значения игнорируются.
- Текст: в дереве нет выделения текста и текстового поля (`input`, `textarea`, `checkbox` доступны только в Rust); введённый текст приходит как события клавиш.
- Границы по сторонам имеют один цвет для всех сторон; `textAlign: justify` рисуется как выравнивание по левому краю.
- `opacity`, `shadow` и `hoverBackground` в Smear и HTML применяются только к блокам, но не к тексту и иконкам.
- Определение попадания следует порядку отрисовки (z, затем порядок потомков); нажатие доходит только до ближайшего слушающего предка.
- Дерево wasm перерисовывается на каждом кадре анимации.


Связанные репозитории: [Smear](../Smear) (реактивный UI поверх Nrl) и [LwLaF](../LwLaF) (среда выполнения приложений, которая открывает окна Nrl).

Лицензия: BSD 3-Clause, см. [LICENSE.md](LICENSE.md).

---

## 中文

### Nrl

Cascade 的原生渲染库：包括 CPU 光栅化器、画布、字体、弹性布局、保留式 UI 树以及原生窗口（Windows、macOS、Linux X11 和 Wayland、Android），全部使用纯 Rust 实现，不依赖外部 crate。它也可以编译为 WebAssembly 在浏览器中运行。

```
cargo check -j 4
cargo check -j 4 --example web --target wasm32-unknown-unknown
```

浏览器演示位于 `web/`（`index.html`、`nrl.js`）和 `examples/web.rs`。`examples/cascade/` 中保存了 Cascade 的界面，这些界面由 Smear 通过 `node ports/cascade/to-nrl.mjs` 生成。

### 与 HTML 和 CSS 的差异

有三个界面使用 Nrl 绘制，它们必须外观一致、行为相同：普通 HTML/CSS 页面、Smear（通过保留式树运行在 Nrl 上的 JavaScript），以及直接调用 Nrl 的 Rust 代码（`Ui` 和 `Element`，有类型约束，不使用 JSON）。三者共享同一套布局、文本和绘制代码，因此下列差异对三者都适用。若树结构本身带来额外限制（JSON 属性名、wasm 键路径），会单独列出。

| 差异 | HTML/CSS | Smear（树） | Rust Nrl |
|---|---|---|---|
| 斜体、衬线体、常规和粗体以外的字重 | 支持 | 不支持 | 不支持 |
| 混合行内文本片段、文本选择、文本输入框 | 支持 | 不支持 | 不支持 |
| 变换、滤镜、阴影、关键帧 | 支持 | 不支持 | 不支持 |
| 网格轨道模板 | 支持 | 仅等宽列 | 仅等宽列 |
| 水平滚动 | 支持 | 仅垂直 | 仅垂直 |

以下是仍然存在的差异：

- 斜体：不存在真正的斜体字形，因此 `italic` 通过将直立轮廓倾斜约 12 度来模拟。没有轮廓的字形（仅位图字体）保持直立。
- 省略号：仅在 `nowrap` 下生效；换行的段落从不会被截断。
- 水平滚动：盒子只能垂直滚动。`scrollLeft` 始终为 0，`scrollWidth` 为测得的内容宽度。
- 网格：等宽列（`columns`）；不支持 `200px 1fr` 之类的轨道模板，也不支持 auto-fit。
- 不支持：`box-shadow`、`transform`、`filter`、盒子的 `opacity`、`position: relative` 和 `sticky`、`float`、`flex-basis`。
- 字体：一个字族加上等宽字体。`serif` 会被绘制为无衬线字体。字重为常规和粗体（600 及以上）；不支持字体族列表。
- `lineHeight` 是乘数；负值会被忽略。
- 文本：树中不支持文本选择和文本输入框（`input`、`textarea`、`checkbox` 仅限 Rust）；输入的文字以按键事件的形式传入。
- 各边边框统一使用一种颜色；`textAlign: justify` 绘制为左对齐。
- Smear 和 HTML 中的 `opacity`、`shadow`、`hoverBackground` 仅作用于盒子，不作用于文本或图标。
- 命中测试遵循绘制顺序（z，然后是子节点顺序）；按压事件只会传递给最近的可监听祖先。
- wasm 树会在每一帧动画中重新绘制。


相关仓库：[Smear](../Smear)（基于 Nrl 的响应式 UI）和 [LwLaF](../LwLaF)（打开 Nrl 窗口的应用运行时）。

许可证：BSD 3-Clause，见 [LICENSE.md](LICENSE.md)。

---

## 日本語

### Nrl

Cascade のネイティブ描画ライブラリです。CPU ラスタライザー、キャンバス、フォント、フレックスレイアウト、保持型 UI ツリー、ネイティブウィンドウ（Windows、macOS、Linux の X11 と Wayland、Android）を含み、外部クレートを使わず純粋な Rust で実装されています。WebAssembly としてブラウザー向けにもビルドできます。

```
cargo check -j 4
cargo check -j 4 --example web --target wasm32-unknown-unknown
```

ブラウザーのデモは `web/`（`index.html`、`nrl.js`）と `examples/web.rs` にあります。`examples/cascade/` には、Smear が `node ports/cascade/to-nrl.mjs` で書き出す Cascade の画面が含まれています。

### HTML と CSS との違い

Nrl で描画される面は 3 つあり、それらは同じ見た目と動作でなければなりません。通常の HTML/CSS ページ、Smear（保持型ツリーを通じて Nrl 上で動く JavaScript）、そして Nrl を直接呼び出す Rust コード（`Ui` と `Element`、型付きで JSON は使いません）です。3 つはすべてレイアウト、テキスト、描画のコードを共有しているため、以下の制限は全部に当てはまります。ツリーが独自に加える制限（JSON のプロパティ名、wasm のキーパス）は、その旨を明記しています。

| 制限 | HTML/CSS | Smear（ツリー） | Rust Nrl |
|---|---|---|---|
| イタリック、セリフ体、通常と太字以外のウェイト | 対応 | 非対応 | 非対応 |
| 行内テキストの混在、テキスト選択、テキスト入力欄 | 対応 | 非対応 | 非対応 |
| 変形、フィルター、影、キーフレーム | 対応 | 非対応 | 非対応 |
| グリッドのトラックテンプレート | 対応 | 等幅の列のみ | 等幅の列のみ |
| 横スクロール | 対応 | 縦のみ | 縦のみ |

残っている制限は次のとおりです。

- イタリック：本物のイタリック書体は存在しないため、`italic` は直立したアウトラインを約 12 度傾けて再現します。アウトラインを持たないグリフ（ビットマップのみのフォント）は直立したままです。
- 省略記号：`nowrap` の場合のみ有効です。折り返す段落が切られることはありません。
- 横スクロール：ボックスは縦方向にのみスクロールします。`scrollLeft` は常に 0 で、`scrollWidth` は計測された内容の幅です。
- グリッド：等幅の列（`columns`）のみです。`200px 1fr` のようなトラックテンプレートや auto-fit はありません。
- 非対応：`box-shadow`、`transform`、`filter`、ボックスの `opacity`、`position: relative` と `sticky`、`float`、`flex-basis`。
- フォント：ファミリー 1 つと等幅の書体です。`serif` はサンセリフとして描画されます。ウェイトは通常と太字（600 以上）のみで、フォントファミリーのスタックはありません。
- `lineHeight` は倍率です。負の値は無視されます。
- テキスト：ツリーにはテキスト選択とテキスト入力欄がありません（`input`、`textarea`、`checkbox` は Rust のみ）。入力された文字はキーイベントとして届きます。
- 辺ごとの境界線は、すべての辺に同じ色が使われます。`textAlign: justify` は左揃えで描画されます。
- Smear と HTML の `opacity`、`shadow`、`hoverBackground` はボックスにのみ適用され、テキストやアイコンには適用されません。
- ヒットテストは描画順（z、次に子の順）に従います。押下イベントは最も近い、イベントを受け取る祖先にのみ届きます。
- wasm のツリーは、アニメーションフレームごとに描き直されます。


関連リポジトリ：[Smear](../Smear)（Nrl 上のリアクティブ UI）と [LwLaF](../LwLaF)（Nrl のウィンドウを開くアプリケーションランタイム）。

ライセンス：BSD 3-Clause。詳細は [LICENSE.md](LICENSE.md) を参照してください。
