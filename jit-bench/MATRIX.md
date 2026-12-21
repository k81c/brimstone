# JIT 高速化手法マトリクス (k81c/brimstone jit/perf, 2026-12-19)

凡例: ● 実装済 / ◐ 部分実装 / ✕ 試して見送り / □ 空白・実装可能 / ■ 境界外（提案のみ・不可能）

## 二次元マトリクス: 手法分類 × 対象ドメイン

| 手法分類 | SMI/整数 | double | 文字列 | bool/null | object/shape | 配列 | closure/scope | call/frame | 制御フロー | code/起動 |
|---|---|---|---|---|---|---|---|---|---|---|
| inline fast path | ● Add/Sub/Mul/Bitwise/Rem/Inc | ● 四則・比較・Math | ◐ index/charCodeAt/length | ● LogNot/typeof/branch | ◐ dense store | ● dense read/store/push/IteratorNext | ● scope/constant | ✕ method-call fusion | ● jump threading | - |
| IC (table) | - | - | ● length/charCodeAt | ● typeof | ● read/store 8way+mega | ● length/push | □ scope IC | ◐ builtin identity | - | - |
| guard repatching (shadow) | - | □ double guard | □ string unit | - | ● own read/store, □ proto/external | □ length/dense shape | □ scope slot | □ closure identity | ◐ shadow flip | ● RW alias |
| known-type facts (LBBV) | ● SMI/imm/const-fold | □ double facts | □ string facts | ● bool | □ shape facts | □ dense facts | - | - | ● compare-branch fusion | - |
| supernode fusion | ● imm演算/compare-branch | □ double compare-branch | □ concat/index | ● branch fusion | ✕ dest forwarding, ◐ CSE | □ length+index | - | ✕ method-call | ● jump threading | - |
| register保持 | ◐ loop contract (Incのみ) | □ double loop reg | - | - | - | □ index reg | - | ■ callee-saved pinning | - | - |
| admission/backoff | ● 全体 | ● | ● | ● | ● | ● | ● | ● short-exit cooldown | ● | ● threshold |
| code生成/配置 | ● stencil C | ● | ● | ● | ● | ● | ● | ● helper pool | ● cold stub/共有exit/alignment | ● arena dual-map/coalesce |
| persistent cache | ● 全体 | ● | ● | ● | ● patch site保存 | ● | ● | ● | ● | ● container |
| speculative/inlining | ■ | ■ | ■ | - | ■ shape epoch | ■ inline alloc | ■ | ■ short-callee inline/frame push | ■ OSR hook追加 | ■ GC跨ぎidentity |
| 多段最適化/SSA/trace | ■ 禁止 | ■ | ■ | ■ | ■ | ■ | ■ | ■ | ■ | ■ |

## 手法一覧（分類・対応範囲・型範囲・状態）

### 実装済 ●
| 手法 | 分類 | 対応範囲 | 型・値の範囲 |
|---|---|---|---|
| SMI演算inline | fast path | Add/Sub/Mul/Bitwise/Rem/Inc/Dec | i32 SMI、overflow時numeric slow |
| double演算inline | fast path | 四則・比較・Neg | double全域、NaN正規化、-0注意 |
| Math inline | fast path+IC | floor/ceil/trunc/abs | SMI/double/NaN |
| 文字列index/charCodeAt | fast path+IC | flat OneByte/TwoByte | concatはfallback |
| length IC | IC | string/array length | dense array / flat string |
| typeof/LogNot/tag branch | fast path | 型判定・真偽 | 全型 |
| property read/store IC 8way+mega | IC | own/proto/transition/external | shape guard、accessor除外 |
| guard repatching read/store/global | shadow | own-inline read/store、global ptr | 単相、poly/proto/externalはshadow flipでICへ |
| dense array read/store/push/IteratorNext | fast path | dense要素・末尾追加・反復 | hole除外、容量内push |
| scope/constant inline | fast path | LoadFromScope/LoadConstant | depth任意 |
| global load IC+repatch | IC+shadow | data property | accessor/flags除外 |
| known-type facts | LBBV | SMI/bool/imm/const-fold | block内、merge/helperで消去 |
| compare-branch fusion | supernode | Relational+JumpTrue/False | SMI比較、bool materialize維持 |
| known-imm supernode | supernode | Add/Sub/Mul/Bitwise/Compare imm | i32即値 |
| jump threading | 制御 | Jump連鎖+branch copy | bool条件 |
| property-read CSE | supernode | 同block直近read再利用 | helper/store/callで無効化 |
| dead pure-write elim | 最適化 | Immediate/Literal/Mov上書き | 読まれない書込みのみ |
| loop register contract | register | Inc slotをR11保持 | helper-free、Inc/Rel/AddSubのみ |
| IC-seeded versioning | profile | compile時にinterp cacheからseed | own/proto/transition、poly4 |
| admission/backoff | 制御 | entry/return/OSR抑制 | short exit種別ごと |
| budget strip-mining | 制御 | pure run一括charge+refund | run最大32 |
| dual-mapped arena | code | Linux memfd/Win section RW+RX | publication 24.4→0.22us |
| helper constant pool | code | call [rip+disp32] | 12→6byte |
| shared exit stubs/coalesce | code | cold exit共有、free-list合体 | stub約5byte削減 |
| persistent cache container | 起動 | append-only 1file、header scan | opt-in、64MiB cap |
| continuation-linked call IC | call | opt-in direct link | 短calleeでは負け、既定off |

### 見送り ✕（計測で負け/破綻）
| 手法 | 理由 |
|---|---|
| method-call fusion | frame handoff支配、省けるのはslot store/loadのみ |
| adjacent dest forwarding | propRead 84.9 vs 72.7ms、layoutコスト |
| budget slice 8192→65536 | budget-exit test破綻+safepoint応答性 |
| direct link既定化 | 短calleeでhelper frame push支配 |
| threshold tuning | 0..128で無感応 |
| guard-only（flipなし） | 多相で238 vs 44.7ms壊滅 |
| per-function persistent cache | I/Oで相殺（containerで解決） |

### 境界外 ■（提案のみ）
callee-saved register pinning / JIT-callable frame push / speculative short-callee inlining / inline allocation (GC protocol) / GC跨ぎcode identity / closure内native-entry ptr / BytecodeFunction内warmup counter / 新OSR hook (straight-line・例外・generator resume・builtin callback) / shape・proto validity epoch / VM layout変更 / 多段最適化・SSA・trace JIT（禁止）

## 空白セル分析（□ 実装可能だが未実装）

| 空白 | 実装可能性 | 期待効果 | リスク/前提 |
|---|---|---|---|
| proto-read repatching | 高: proto ptr+disp+guard cellをimm化、flip併用 | protoRead 19ms→更に | guard cell検証を残す設計 |
| external read/store repatching | 高: dispをindex化しvec load追加 | 外部プロパティ多いobject | vec再確保でindex有効性 |
| length repatching | 中: shape imm+array/string mode分岐 | arraySum/string length loop | mode patch設計 |
| dense-index shape repatch | 中: shape imm+dense check省略 | arraySum/arrayMap | dense→hole遷移guard |
| scope slot repatching | 中: scope ptrはclosure依存、depth固定時 | closureLoop | scope同一性guard必須 |
| builtin identity repatch | 高: charCodeAt/Math/push identity imm | stringOps/doubleMath | 既存IC check置換 |
| double known-type facts | 中: double slotのtag check省略 | doubleMath 64ms | NaN/SMI混在の正確性 |
| double compare-branch fusion | 中: ucomisd+branch | double loop | NaN unordered処理 |
| string concat fast path | 低-中: rope生成はalloc伴う | stringOps | GC protocol境界に近い |
| SetArrayProperty append inline | 高: dense末尾追加 | array literal構築 | objectAlloc系 |
| SMI modulo imm stencil | 高: RemImm | compareLoop i%3 | 除数0/-1 edge |
| transition store repatch | 中: 新shape imm+guard | objectAlloc初期化 | shape遷移の再現性 |
| string unit repatch | 中: unit ptr imm | stringIndex | GCでcode全消去が前提 |

結論: 空白は「repatchingの横展開（proto/external/length/dense/scope/builtin）」と
「double系facts/fusion」「小さいinline追加（SetArrayProperty/RemImm）」に集中。
call/frame列とspeculative行は境界で塞がれており、残る負け（callLoop/methodCall/
closureLoop/arrayMap/fib）はほぼ全てそこに起因する。

## 空白セルチャレンジ結果 (2026-12-19 16:11-16:30)
- SetArrayProperty append inline: ● 採用 (790f2455, ローカル・未push)
- proto/external read repatching: ✕ 却下 (prelude v2動作するが単相 propRead/protoRead 20/19->25ms)
- double compare-branch fusion: ✕ 却下 (doubleMath 64->63, intLoop 26->29)
- length/dense-index・scope/builtin identity repatching: 評価のみ (既に速く headroom小)
- SMI modulo imm: 既にinline済み
最終 bench jit 858 vs interp 1889 (2.20x), tests 89/89 + 22/22。
