# JIT 高速化手法サーベイ (2026-12-26)

> Imported to jit/integrated 2026-12-27 from jit/perf tip d9541940
> (d6bf804d survey, refreshed on perf). Rankings below are under
> jit/perf constraints; integrated status is in NOTES.md.

対象: `jit/perf` a7da1fe(1 章の修正を除く)、`jit/integrated` a6f3a56。
目的: 論文・他実装の手法を集め、jit/perf の制約下で実装できるかを分類し、見込み順に並べる。

**根拠の印**: 〔実測〕= 今回この環境で計測 / 〔記録〕= 両ブランチの NOTES.md の計測値 /
〔文献〕= 出典の数値(他エンジンの値で、Brimstone での効果ではない) / 〔推定〕= 未検証の見立て。

## 0. 結論

1. **最優先だった既存 JIT の性能バグ 2 件は修正済み**(2026-12-26、JIT 側ファイルのみ)。
   - IC group 衝突: プロトタイプ読み取りサイトが多いループで、JIT がインタプリタの 2.5〜15 倍遅くなる。
     修正で最大 27 倍改善した〔実測〕。integrated では以前から修正済み。
   - 専用 IC のない組み込み呼び出し: JIT 有効時に 1.2〜1.9 倍遅くなる〔実測〕。jit/integrated にも移植済み
     (cfa34f4)。
2. **次は integrated で実証済みの「上流由来ファイル改変 0 行」の技法の移植。** ループレジスタキャッシュ
   (bench −22%)とインラインプラン拡張が大きい〔記録〕。添付 MATRIX で ■(境界外)とされた
   callee-saved pinning も改変 0 行だった。
3. **どちらのブランチにもない新規候補**のうち、TypedArray 要素 inline は実装済み。Math/String/Array 組み込みの追加も実装済み。
   小さい関数の `call`/`apply` と getter の展開、private field と `instanceof`、RegExp JIT も
   両ブランチに実装済み。残りはループピーリングが有望。
4. **1 ソースから両 tier を作る統合手法**は jit/integrated 向け。最初の一歩は「命令定義の共有生成」(4.2 節)。
5. IC の読み取り命令を数個削る類の最適化は、もう追わない。文献でも jit/perf の実測でも効果が出ていない(5 節)。

### 分類

| 記号 | 意味 |
|---|---|
| **A** | JIT 側ファイルだけで実装可。上流由来ファイルの改変 0 行 |
| **B** | 小さな改変が必要(アクセサ、オフセット公開、既存フック行の差し替え)。**採否は要判断** |
| **C** | インタプリタ・VM・GC の改変が必要。jit/integrated で扱う |
| **D** | 見送り(実測で負け、前提不成立、または方針で除外) |

「JIT 側ファイル」= `jit.rs`, `jit/`, `code_cache.rs`, `vm/jit_*.rs`, `vm/jit_bridge/`, `build.rs`。
`common/options.rs` は上流にもあるが、以下の改変行数の集計からは除いた。
現在の jit/perf は、これ以外で `vm.rs` +184/−86、`gc/heap.rs` +30/−12、`string_value.rs` +20/−1 などを
origin/main に対して持つ。

embed API への影響は分類とは別に見る。A でも `ExecutionControl` の safepoint/budget 会計と、
ネスト dispatch の深さ制限は守る必要がある。

## 1. 今回見つかった性能バグ(修正済み・分類 A)

### 1.1 `fill_ic` が空き way を使わず、他サイトを追い出す

場所: `vm/jit_bridge.rs` の `fill_ic`。
修正前の way 選択は「自分と key が違う最初の way」を選ぶ。空き way があっても、先頭 way を持つ別サイトを
追い出すため、同じ group に入った 2 サイトが交互にミスし続ける。IC 表は 1024 エントリ = 8-way × 128 group
なので、サイト数が増えると必ず衝突する。単相の own 読み取りは guard repatching で IC を通らず、影響を受けない。

`N` 個のプロトタイプ読み取りを 1 ループに並べた計測(ms、5 回中の最良を 3 プロセスで取り、その最小)〔実測〕:

| サイト数 | interp | jit 修正前 | jit 修正後 |
|---:|---:|---:|---:|
| 4 | 68 | 17 | 22 |
| 16 | 48 | **146** | 20 |
| 32 | 55 | **136** | 20 |
| 64 | 52 | **404** | 22 |
| 96 | 39 | **599** | 22 |

- 修正: 同じ key+shape の way → 空き way → 最後の way、の順に選ぶ(integrated の eda3dfe と同じ規則)。
- 確認: way 選択の単体テストと、1 group を超える読み取りサイトの統合テストを追加。
- `bench.js` / `realworld.js` への効果は**判定できなかった**。マシン速度が約 1.22 倍の幅で二値的に変動し、
  A/B の差と区別がつかない。4 サイト以下の差もこの変動の範囲。
- 再現: `micro/ic_group_collision.js`(コード生成の形が表の計測と違い、32 サイト以上で発生。96 サイトで 516→44ms、interp 71ms)。
  何サイトから衝突するかは pc のハッシュ次第。既存 bench はサイト数が少なく、この問題を検出できない。

### 1.2 専用 IC のない組み込みで、毎回すべての候補を空振りする

場所: `jit_execute_call_bytecode` と `record_inline_site`。
修正前の組み込み呼び出しは、fusion 対象 12 種との照合と最大 9 個の `jit_try_*` を順に試し、すべて外れてから汎用呼び出しに入る。
統計では segment からの離脱は予算切れだけで、遅さの原因は区間の出入りではない。

修正: 関数 ID から試すべき fast path を 1 回で決める表(`BuiltinFastPath`)に置き換えた。各 helper の identity・realm
検査はそのまま残る。embed API で登録されたホスト関数の ID は表の範囲外で、従来どおり汎用呼び出しに入る。

最良値(ms、30 万回)〔実測〕:

| 操作 | interp | 修正前 | 修正後 |
|---|---:|---:|---:|
| `Math.sqrt` | 13 | 23 | 13 |
| `Math.max` | 15 | 22 | 14 |
| `Math.imul` | 13 | 20 | 12 |
| `Math.round` | 14 | 22 | 13 |
| `Math.random` | 12 | 16 | 13 |
| `Array.isArray` | 11 | 21 | 12 |
| `String.fromCharCode` | 15 | 27 | 17 |
| `str.indexOf` | 14 | 27 | 18 |
| `str.startsWith` | 14 | 25 | 16 |
| `str.slice` | 17 | 29 | 21 |
| `arr.indexOf` | 33 | 53 | 41 |
| `arr.includes` | 26 | 42 | 32 |
| `arr.slice` | 29 | 44 | 35 |

速度変動の影響を受けない命令数(1 反復あたり、callgrind):

| 操作 | interp | 修正前 | 修正後 |
|---|---:|---:|---:|
| `Math.sqrt` | 740 | 1322 | 804 |
| `Math.max` | 839 | 1318 | 869 |
| `Array.isArray` | 762 | 1236 | 743 |
| `String.fromCharCode` | 872 | 1421 | 903 |
| `str.indexOf` | 1078 | 1649 | 1160 |

- 遅さはほぼ解消したが、同等になっただけで速くはない。上回るには専用 fast path が必要(2.2-2)。
- 計測の注意: JIT は RW 別名からコードを書き換えるため、valgrind には `--smc-check=all` が必須。
  付けないと guard repatching が反映されず、存在しない IC ミスが見える。
- 再現: `micro/builtin_gap.js`。

## 2. jit/perf で実装できる手法(見込み順)

### 2.1 integrated からの移植(効果は計測済み)

「上流改変」は integrated のコミットが上流由来ファイルに加えた行数。
各コミットは積み重なっているため、単独では cherry-pick できない場合がある。

| 順 | 手法 | 分類 | 上流改変 | 効果〔記録〕 | コスト・注意 |
|---:|---|---|---|---|---|
| 1 | ループの複数スロット・レジスタキャッシュ + dense length/elements hoist (67f24ca) | A | 0 | bench 359→278ms (−22%)。arraySum 31→11、doubleMath 53→30 | pinning(次項)が前提。型が途中で変わるループは区間を抜けて遅くなる |
| 2 | callee-saved register pinning (a2cf2ca) | A | 0 | 単独ではほぼ中立 (bench +0.5%, realworld −0.7%) | 1 の土台。Windows unwind 情報と persistent cache の ABI 版更新が必要 |
| 3 | インラインプラン拡張: 2〜4 相、scope-store fusion、CallArg、callee 内ループ、相互再帰 (06d20a8) | A | 0 | poly4 1513→44ms、forEachAcc 494→25、callbackPipeline 23→11 | poly4 の比較元は chain call 導入後の値。jit/perf では要再計測 |
| 4 | plan 成熟時の無効化を caller だけに限定 (6669578, 2f69ca0) | A | 0 | typescript 1.225→1.265、terser 1.36→1.46(同ラウンドの合算) | jit/perf は成熟のたびに全コードを消す(上限 32 回)。resume 検査を必ず併せて入れる |
| 5 | code cache 拡大、バイト予算、clock eviction、再コンパイル抑制 (509b97f, ee48e22, 6b968e0) | A | 0 | Web Tooling 幾何平均 0.68→0.78、typescript のコンパイル 46,249→1,772 回 | 大規模プログラム向け。小さな bench では中立 |
| 6 | 生成コードによる frame push(chain call)(581c6f2, 0fbcb53, a6f3a56) | **B** | +25 (`function.rs` 9, `vm.rs` 16) | realworld −13%。treeTraversal 189→77、callbackPipeline 76→23 | 2 が前提。過去に chain 由来のフラグ漏れバグがあり、検証負荷が高い |
| 7 | GC をまたぐコード・IC の維持 (828ed0e) | **B** | +55/−3 | realworld −4.3%、gc_many のコンパイル 2419→122 回 | 下の代替案なら上流改変をほぼ増やさずに済む可能性がある |
| 8 | shape/global epoch による proto 読み取りの repatching (9caa503) | **B** | +58/−1 | bench −3.5%、protoRead 20→16 | jit/perf 単独版は単相を遅くして却下済み。epoch なしで再試行しない |
| 9 | bump allocation の inline 化 (182f855 ほか) | **B〜C** | 約 +140(`heap.rs` 48, `vm.rs` 33 など) | bench −6.7%、realworld −8.3%、objectAlloc 33→9 | GC の割り当て規約に触れる。integrated に残すのが無難 |

**7 の代替案(設計のみ・未検証)**: GC の root 走査は既に `self.jit.invalidate_for_gc()` を呼んでいる。
この 1 行を `self.jit.visit_roots(visitor)` に差し替え、コードキャッシュの key と埋め込みアドレスを**強参照として**訪問すれば、
その場で移動先アドレスが得られ、GC 側に弱参照用フックを足さずに済む。
代償は、cache に残る関数と shape の寿命が延びること(件数は表のサイズで抑えられる)。
WeakRef や FinalizationRegistry の回収も遅れ得るので、embed API の利用側に影響がないか確認が要る。

### 2.2 新規候補(integrated にもないもの)

| 順 | 手法 | 分類 | 現状の計測〔実測〕 | 見込み〔推定〕 | 出典・参考 |
|---:|---|---|---|---|---|
| 済 | TypedArray 要素の inline 読み書き、`length` | A(上流改変 0 行) | 対 interp で約 4〜6x、修正前 JIT 比で約 4〜7x。`i < a.length` ループは 95→17ms | 実装済み(2026-12-26、jit/integrated には 650b7c5 で移植)。詳細は NOTES | JSC は typed array 用の IC handler を持つ [W1] |
| 済 | 組み込みの追加: Math 8 種、`fromCharCode`、String 7 種、Array 4 種(計 20) | A(上流改変 0 行) | 対 interp で約 2〜8x。Array slice のみ約 1.4x | 実装済み(2026-12-26、jit/integrated には 650b7c5 で移植)。詳細は NOTES |
| 済 | `f.call` / `f.apply` を inline plan に渡す | A(上流改変 0 行) | 対 interp で約 20x(小さい関数)。大きい関数・`arguments` は従来どおり | 両ブランチに実装済み(2026-12-26、integrated は 028f898)。詳細は NOTES |
| 済(getter) | getter を inline plan で展開。setter は未対応 | A(上流改変 0 行) | 対 interp で約 13〜20x(小さい getter) | 両ブランチに実装済み(2026-12-26、integrated は 028f898)。詳細は NOTES |
| 済 | private field (`#x`) と `instanceof` | A(上流改変 0 行) | 対 interp で private 約 7〜20x、`instanceof` 約 7x | 中 | 両ブランチに実装済み(2026-12-26、integrated は b1bdbdf)。private setter とコンストラクタでの field 定義は未対応。詳細は NOTES |
| 済 | RegExp JIT(bytecode からの直接生成) | A(`matcher.rs` に呼び出し口 5 行) | 修正前 JIT 比で約 1.2〜5.6x、専用ベンチの命令数 −50% | 長い文字列・反復ほど効く | 両ブランチに実装済み(2026-12-26、integrated は b1bdbdf)。split・matchAll・関数での replace にも効く。詳細は NOTES |
| 7 | ループピーリング(1 周目を複製し、型事実を 2 周目以降へ渡す) | A | — | 中。レジスタキャッシュの入口 guard で救えない polymorphic ループ向け | LuaJIT は guard が多い言語では LICM より複製+冗長除去が有効とする [L1] |
| 8 | 版数上限つき BBV(合流点で事実を捨てず、2〜3 版まで複製) | A | — | 中。現在の facts は合流点で消える | 上限 5 版で型検査を 71% 削減、最大 50% 高速化〔文献〕[B1] |
| 9 | callee 入口・戻り先の型特殊化 | A(chain call 前提) | — | 中。inline できない呼び出しに効く | 型検査 94.3% 削減、平均 14.5% 高速化、コード +2.2%〔文献〕[B2] |
| 10 | 合流点での 1 レジスタ複数スロット対応と定数追跡 | A | — | 小〜中 | Wizard では定数追跡が最も効き、次が複数スロット。定数畳み込み自体は小さい〔文献〕[T1] |
| 11 | arena を実行ファイルの ±2GB 以内に置き、helper を直接 call | A | — | 小。CPU 依存 | V8 は間接 call の予測失敗を避けるため採用 [V1] |
| 12 | shape 違い・同一 offset の IC エントリ統合(Stub Folding) | A | poly 8way まで対応済み | 小。8 相超のみ | SpiderMonkey で最大 25%。ただし jshint 系で悪化例〔文献〕[S1] |

RegExp JIT の補足: 既存 matcher には memchr による開始位置フィルタと必須リテラルフィルタがあり、「候補位置へ飛ぶ」利得は
すでに取れている。そのため 5x をそのまま期待しない。V8 の計測でも、改良後のインタプリタは短い入力では JIT に近い [R3]。
着手前に、matcher 本体の時間割合を測る必要がある。

### 2.3 コード変更なしで得られるもの

| 項目 | 効果〔記録・integrated で計測〕 | 注意 |
|---|---|---|
| PGO ビルド | realworld jit −12〜17%、interp −22〜24% | 配布ビルドの選択。学習に使った suite での値なので上限寄り |
| `--max-heap-size 64MB` | realworld 1779→1511ms、最大 RSS 219→76MB | 生存データが大きい用途では不可。上限を小さくしすぎると GC 頻発で悪化 |

### 2.4 推奨する順序

1. (完了)1.1 と 1.2 の修正(両ブランチ)。
2. (完了)TypedArray と組み込みの追加。
3. 2.1-4 と 2.1-5(無効化の限定、cache の拡張)。大規模プログラムの安定化。
4. 2.1-2 → 2.1-1 → 2.1-3(pinning → レジスタキャッシュ → plan 拡張)。
5. B 分類(chain call、GC をまたぐ維持)を入れるか判断する。
6. ピーリング、BBV は、事前プロファイルで余地を確かめてから。

今回の環境では 2 割未満の時間差を判定できなかった。callgrind の命令数比較(1.2 節の注意を参照)を併用するのがよい。

## 3. 添付 MATRIX.md からの更新

添付は 2026-12-19 時点で、以降の実装が反映されていない。

| MATRIX の記載 | 現在の jit/perf |
|---|---|
| ■ short-callee inline / speculative inlining | ● 実装済み。identity guard のミスを helper に流し、deopt なしで成立 |
| ✕ method-call fusion | 別方式(inline plan)で解決。methodCall 71→10ms |
| ■ builtin callback からの JIT 実行 | ● callback fusion で実装済み(map/filter/sort/Map・Set forEach など) |
| □ double known-type facts | ● 遅延正規化とループ持ち越しで実装済み |
| □ string concat fast path | ● 短い flat 連結と rope 連鎖で実装済み |
| □ builtin identity(charCodeAt/Math のみ) | ● Map/Set、split/join、RegExp、Number、Object.keys 系まで拡張 |
| ◐ SMI double 混在の Bitwise | ● ToInt32 変換を inline 化 |
| ■ callee-saved pinning | integrated で実装済み。**上流改変 0 行のため境界外ではない** |
| ■ GC 跨ぎ identity | integrated で +55 行。強参照方式なら縮む可能性(2.1) |
| ■ JIT-callable frame push | integrated で +25 行 |
| □ proto/external repatching | 単独では却下済み。epoch(+58 行)との併用で成立 |

## 4. jit/integrated 向け: JIT とインタプリタの統合

### 4.1 統合度による分類

| 段階 | 手法 | 代表例 | Brimstone での位置づけ |
|---|---|---|---|
| L0 | frame 配置の共有 | Sparkplug [V2]、Deegen [D1] | 達成済み。exit も OSR も frame 変換なし |
| L1 | IC・feedback の共有 | CacheIR [S2]、LibJS [LB1] | 一部達成。IC は interpreter cache から seed、feedback vector は E1 で導入 |
| L2 | **命令定義・decoder の共有生成** | LibJS は同じ `interpreter.flap` から JIT の decoder も生成 [LB1] | **未着手。最初に取り組む候補** |
| L3 | **意味定義を 1 本にし、両 tier を生成** | Deegen [D1]、Druid [DR1]、weval [WE1] | 研究段階。限定 opcode で試作する価値あり |
| L4 | IR を挟む最適化 tier | LibJS [LB1][LB2]、Maglev | 現在の方針(多段最適化の禁止)に反する |

### 4.2 候補と見込み

| 順 | 手法 | 期待 | 難所 |
|---:|---|---|---|
| 1 | **opcode メタデータの単一化**: 副作用、GC 有無、読み書きスロット、route、サイズを `instruction.rs` の宣言から生成し、JIT の `route()` や facts 消去を導出 | 速度より**正しさと保守**。過去のバグ(GC をまたぐ生値、resume pc、flag 漏れ)は、この種の規約が手書きで散在していることと関係が深い | 上流の命令追加に追従できるマクロ設計 |
| 2 | **IC レシピのデータ化**(CacheIR 縮小版): guard + load 列を 1 形式で持ち、interpreter は解釈、JIT は展開 | IC 種別追加の二重実装を解消。kind bit の取り違え(a7da1fe で修正)を型で防げる | 既存 cache 形式の置き換え |
| 3 | **helper 本体の共有**: `jit_*` helper と interpreter handler を同じ関数にする | fast path が interpreter にも効き、上流にも提案しやすい。JIT 側約 2 万行の縮小 | handler の境界をそろえる大規模な整理 |
| 4 | **Rust handler から stencil を抽出**(copy-and-patch) | 意味定義が 1 本になる。コンパイル速度は現状約 9µs なので利得ではない | rustc 出力の relocation とレジスタ規約が不安定。TPDE 論文の比較では copy-and-patch のコードは LLVM -O0 より 2.38x 遅い [TP1] |
| 5 | **interpreter からの meta-compile**(Druid 型) | interpreter の平均 2x、手書き JIT の 0.7x。約 60 箇所の注釈で済んだ例〔文献〕[DR1] | 現在の手書き JIT(約 4〜7x)より**遅くなる**公算。cold opcode の補完用途に限る |
| 6 | **weval 型の部分評価** | SpiderMonkey interpreter で 2.17x〔文献〕[WE1] | 対象は Wasm。x86-64 native に同等の道具がない |
| 7 | **tail-call dispatch**(`become`) | interpreter 高速化。VM 比で x86 の Fibonacci 4.70→3.23、Mandelbrot 264→175〔文献〕[TC1] | nightly 限定。本リポジトリは stable 1.100.1 固定。Wasm では逆に大幅悪化 |
| 8 | generator/async の continuation を JIT 入口にする | LibJS は ARES-6 Basic −50%〔文献〕[LB3] | 中断 frame の配置共有。現状 generator は対 interp 1.1〜1.3x〔実測〕 |
| 9 | 文字列 for-of の iterator 確保を省く | JSC で 1.06〜1.29x〔文献〕[W3] | interpreter、GC、exit すべてが sentinel 表現を理解する必要 |

推奨は 1 → 2 → 3。1 は挙動を変えずに入れられ、2 と 3 の土台になる。
LibJS は 2026 年に手書き asm interpreter → 自作 DSL (Flap) → JIT へ進み、JIT の decoder をその DSL から生成した。
「先に interpreter の定義を機械可読にし、そこから JIT を導く」順序の実例になる。

### 4.3 integrated で実装済みの VM 改変(jit/perf には入れない)

| 手法 | 上流改変 | 効果〔記録〕 |
|---|---|---|
| 占有率ベースの heap 成長 | +174/−8 | realworld jit −15%、interp −10% |
| closure の length/name/prototype 遅延 | +679/−167 | callbackPipeline 159→123 |
| Map/Set の seed 付き hash と single probe | +730/−139 | mapSetOps −7.7% |
| JSON fast path | +1034/−54 | stringify 2.16x、parse 1.35x |
| elements kind | +574/−45 | 既定 sort 1659→126ms。bench 全体は中立 |
| 文字列表現(slice、分割 builder) | +988/−367 | bench 0.983x、realworld 0.998x |
| feedback vector と収益性試行 | +214/−2 | megamorphic leaf 766→352ms。bench 中立 |
| construct の chain + inline 確保 | +24/−1 | 2 フィールド生成 246→35ms |
| for-in 列挙 cache | +553/−11 | 3〜5.5x |

heap 成長と JSON は JIT と独立しており、上流への提案候補になる。上流に入れば jit/perf の追従負担なしで恩恵を受けられる。

## 5. 見送り(分類 D)

| 手法 | 理由 |
|---|---|
| IC の memory load を即値化して削る | Hopc の実験では読み取りを減らしても平均 0.03% 低下。CPU が先行実行で吸収していた [H1]。jit/perf でも proto/external 版は悪化 |
| tag register | 即値を短くする技法で、狙いはコードサイズ。上と同じ理由で優先度が低い |
| copy-and-patch / TPDE への置き換え | コンパイル約 9µs、公開 0.22µs で律速ではない。TPDE は SSA 入力が前提 |
| background compile | 1 回の生成が小さすぎる。LibJS のような重い最適化 tier 向け |
| huge page / code layout 最適化 | 既定の cache は 256 本。今回見た body は約 2KB で、総量が小さく iTLB 圧迫の前提がない |
| 閾値調整、早期コンパイル | 0〜128 で無感応、閾値 1 は悪化〔記録〕 |
| LRU による IC 並べ替え | SpiderMonkey での評価は「結果はまちまち」、最悪のサブテストは大幅悪化 [S1] |
| scalar replacement、世代別 GC | integrated で計測のうえ却下。再検討条件は同 NOTES の E2 |
| trace JIT、SSA 最適化 tier、多段化 | 方針で除外。CPython の trace 型 JIT も 3.15 時点で x86-64 +7〜8% [P1] |
| script context の mutable heap number | Brimstone の double は Value に直接入り、heap 確保がないため対象外 [V3] |

## 6. 調査の限界

- 本文を読んだもの: arXiv 論文 12 本のうち主要な節、LibJS の PR、Boa の議論、YJIT の PR。
  V8、JSC、YJIT、Erlang、CPython、go-quickjs、SpiderMonkey の記事・論文は Parallel の抜粋取得で確認した。
- 読めなかったもの: WebKit bug 277992(適応型 DataIC)は表題のみ、JSC megamorphic cache の 2023 年コミットは 403。
- TinyFish はプロファイル設定用ツールしか提供されておらず、検索・取得には使っていない。
- 〔記録〕の値は integrated の環境・版での計測。jit/perf に移したときの効果は再計測が必要。
- Windows は今回検証していない。

## 7. 出典

- [B1] Simple and Effective Type Check Removal through Lazy Basic Block Versioning — https://arxiv.org/abs/1411.0352
- [B2] Interprocedural Type Specialization of JavaScript Programs Without Type Analysis — https://arxiv.org/abs/1511.02956
- [D1] Deegen: A JIT-Capable VM Generator for Dynamic Languages — https://arxiv.org/abs/2411.11469
- [DR1] Meta-compilation of Baseline JIT Compilers with Druid — https://arxiv.org/abs/2502.20543
- [G1] go-quickjs v0.48.0 — https://github.com/go-quickjs/go-quickjs/releases/tag/v0.48.0 (設計: https://github.com/go-quickjs/go-quickjs/blob/main/docs/jit-design.md)
- [H1] The False Lead of Optimizing Inline Caches — https://arxiv.org/abs/2502.20547
- [L1] LuaJIT `lj_opt_loop.c` — https://docs.rs/crate/wmlua-src/0.1.1/source/luajit2/src/lj_opt_loop.c
- [LB1] LibJS JIT: https://github.com/LadybirdBrowser/ladybird/pull/12592 , https://github.com/LadybirdBrowser/ladybird/pull/12594 , https://github.com/LadybirdBrowser/ladybird/pull/12595
- [LB2] LibJS JIT 既定有効化(主スレッド命令数 −53.5%) — https://github.com/LadybirdBrowser/ladybird/pull/12613
- [LB3] LibJS generator の JIT — https://github.com/LadybirdBrowser/ladybird/pull/12767
- [P1] What's New in Python 3.15 — https://docs.python.org/3/whatsnew/3.15.html
- [R1] SquirrelFish Extreme — https://webkit.org/blog/214/introducing-squirrelfish-extreme
- [R2] V8 RegExp architecture — https://github.com/v8/v8/blob/main/docs/regexp/architecture.md
- [R3] Improving V8 regular expressions — https://v8.dev/blog/regexp-tier-up
- [S1] On Policy Decisions of Polymorphic Inline Caches — https://webdocs.cs.ualberta.ca/~amaral/thesis/NathanHendersonMSc.pdf (概要: https://dl.acm.org/doi/abs/10.5555/3615924.3615936)
- [S2] CacheIR: The Benefits of a Structured Representation for Inline Caches — https://bernsteinbear.com/assets/img/cacheir.pdf
- [T1] Whose baseline compiler is it anyway? — https://arxiv.org/abs/2305.13241
- [TC1] A tail-call interpreter in (nightly) Rust — https://www.mattkeeter.com/blog/2026-04-05-tailcall/
- [TP1] TPDE: A Fast Adaptable Compiler Back-End Framework — https://arxiv.org/abs/2505.22610
- [V1] Short builtin calls — https://v8.dev/blog/short-builtin-calls
- [V2] Sparkplug — https://v8.dev/blog/sparkplug
- [V3] Turbocharging V8 with mutable heap numbers — https://v8.dev/blog/mutable-heap-number
- [W1] JSC pre-generated handler IC thunks — https://github.com/WebKit/WebKit/pull/84791 , https://github.com/WebKit/WebKit/commit/d4f5ee762996457ca62432a9ef08f7ccf35b850d
- [W2] JSC private field megamorphic IC — http://webkitweekly.com/report/2026-W47/commits/567d5ec90f
- [W3] JSC String iteration without JSStringIterator — http://webkitweekly.com/report/2026-W39/commits/5330149c55
- [WE1] Partial Evaluation, Whole-Program Compilation — https://arxiv.org/abs/2411.10559

その他に確認したもの: Extending BBV with Typed Object Shapes (https://arxiv.org/abs/1507.02437)、
Copy-and-Patch (https://arxiv.org/abs/2011.13127)、YJIT 3.4 (https://railsatscale.com/2025-01-10-yjit-3-4-even-faster-and-more-memory-efficient/)、
Boa の Cranelift 試作 (https://github.com/boa-dev/boa/discussions/4487)。Boa の試作は NavierStokes 2.16x の一方で
RayTrace 0.86x・EarleyBoyer 0.91x と悪化しており、helper 呼び出しが増えると JIT が負ける点は、修正前の 1.2 節と同じ構図になる。
