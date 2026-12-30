# JIT 高速化手法サーベイ (2026-12-26、2026-12-28 更新)

> Imported to jit/integrated 2026-12-28 from jit/perf tip 2083a886
> (together with ENGINE_ANALYSIS.md). Rankings below are under
> jit/perf constraints; integrated status is in NOTES.md.

対象: `jit/perf` a7da1fe(1 章の修正を除く)、`jit/integrated` a6f3a56。
目的: 論文・他実装の手法を集め、jit/perf の制約下で実装できるかを分類し、見込み順に並べる。

2026-12-28 の更新: 2025〜2026 年の論文と 13 エンジンを追加で確認した。適用外と判断したエンジンの分析は
[`ENGINE_ANALYSIS.md`](ENGINE_ANALYSIS.md) に分けた。追加計測は `jit/perf` bd30986 で行った。

2026-12-30: 適用する順番は [`STRATEGY.md`](STRATEGY.md) に移した。V8 の設計文書、jissan、jsmini、LibJS、CGO 2026 の論文から
取り入れることもそちらにまとめた。この文書は手法の分類と根拠として残す。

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
   両ブランチに実装済み。残りの新規候補で、最優先と言えるものは今はない。
   プロパティ読み取りの再利用(2.2-13〜15)は、micro では命令数 −21〜42% だったが、
   **実プログラムでは最大でも約 1%** で、見送る(2.5 節)〔実測〕。
   **先に直すべきなのは、実ライブラリで JIT がインタプリタより遅いこと**(2.6 節、TypeScript で約 1.7 倍の時間)〔実測〕。
4. **1 ソースから両 tier を作る統合手法**は jit/integrated 向け。最初の一歩は「命令定義の共有生成」(4.2 節)。
   もう一つの柱は**正しさの機械的な検査**(GC をまたぐ生値の検出、JIT と interpreter の状態比較。4.2-10、11)。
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
2026-12-26 時点の jit/perf は、これ以外で `vm.rs` +184/−86、`gc/heap.rs` +30/−12、`string_value.rs` +20/−1 などを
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
| 4 | plan 成熟時の無効化を caller だけに限定 (6669578, 2f69ca0) | A | 0 | typescript 1.225→1.265、terser 1.36→1.46(同ラウンドの合算) | **jit/perf に移植済み**(2026-12-28、2.6 節)。resume 検査も含む |
| 5 | code cache 拡大、バイト予算、clock eviction、再コンパイル抑制 (509b97f, ee48e22, 6b968e0) | A | 0 | Web Tooling 幾何平均 0.68→0.78、typescript のコンパイル 46,249→1,772 回 | **cache 拡大、バイト予算、clock eviction、表の拡大は jit/perf に移植済み**(2026-12-28、2.6 節)。追い出し後の再コンパイル抑制は、integrated の feedback 構造が前提のため未移植 |
| 6 | 生成コードによる frame push(chain call)(581c6f2, 0fbcb53, a6f3a56) | **B** | +25 (`function.rs` 9, `vm.rs` 16) | realworld −13%。treeTraversal 189→77、callbackPipeline 76→23 | **jit/perf には別方式で実装済み**(2026-12-28、上流改変 0 行、2 も不要)。関数ごとの表を使う。APP_GAP 7 節 |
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
| 済 | 組み込みの追加: Math 8 種、`fromCharCode`、String 7 種、Array 4 種(計 20) | A(上流改変 0 行) | 対 interp で約 2〜8x。Array slice のみ約 1.4x | 実装済み(2026-12-26、jit/integrated には 650b7c5 で移植)。詳細は NOTES | — |
| 済 | `f.call` / `f.apply` を inline plan に渡す | A(上流改変 0 行) | 対 interp で約 20x(小さい関数)。大きい関数・`arguments` は従来どおり | 両ブランチに実装済み(2026-12-26、integrated は 028f898)。詳細は NOTES | — |
| 済(getter) | getter を inline plan で展開。setter は未対応 | A(上流改変 0 行) | 対 interp で約 13〜20x(小さい getter) | 両ブランチに実装済み(2026-12-26、integrated は 028f898)。詳細は NOTES | — |
| 済 | private field (`#x`) と `instanceof` | A(上流改変 0 行) | 対 interp で private 約 7〜20x、`instanceof` 約 7x | 中 | 両ブランチに実装済み(2026-12-26、integrated は b1bdbdf)。private setter とコンストラクタでの field 定義は未対応。詳細は NOTES |
| 済 | RegExp JIT(bytecode からの直接生成) | A(`matcher.rs` に呼び出し口 5 行) | 修正前 JIT 比で約 1.2〜5.6x、専用ベンチの命令数 −50% | 長い文字列・反復ほど効く | 両ブランチに実装済み(2026-12-26、integrated は b1bdbdf)。split・matchAll・関数での replace にも効く。詳細は NOTES |
| 7 | ループピーリング(1 周目を複製し、型事実を 2 周目以降へ渡す) | A | — | 中 → **小〜中に下方修正**。レジスタキャッシュの入口 guard で救えない polymorphic ループ向け | LuaJIT は guard が多い言語では LICM より複製+冗長除去が有効とする [L1]。go-quickjs は値の数が 9〜54% 増え、同じ段階の変更全体で初回実行が最大 22% 悪化〔文献〕[G2] |
| 8 | 版数上限つき BBV(合流点で事実を捨てず、2〜3 版まで複製) | A | — | 中。現在の facts は合流点で消える。ただし SMI の分岐 2 つの micro では、分岐なしとの命令数差が出なかった〔実測〕 | 上限 5 版で型検査を 71% 削減、最大 50% 高速化〔文献〕[B1]。上限を増やすと検査が増える場合もある [B3]。cloison は関数サイズで上限を 4/2/1 に変える [C1] |
| 9 | callee 入口・戻り先の型特殊化 | A(chain call 前提) | — | 中。inline できない呼び出しに効く | 型検査 94.3% 削減、平均 14.5% 高速化、コード +2.2%〔文献〕[B2] |
| 10 | 合流点での 1 レジスタ複数スロット対応と定数追跡 | A | — | 小〜中 | Wizard では定数追跡が最も効き、次が複数スロット。定数畳み込み自体は小さい〔文献〕[T1] |
| 11 | arena を実行ファイルの ±2GB 以内に置き、helper を直接 call | A | — | 小。CPU 依存 | V8 は間接 call の予測失敗を避けるため採用 [V1] |
| 12 | shape 違い・同一 offset の IC エントリ統合(Stub Folding) | A | poly 8way まで対応済み | 小。8 相超のみ | SpiderMonkey で最大 25%。ただし jshint 系で悪化例〔文献〕[S1] |
| 13 | 直線コード内のプロパティ読み取り再利用を複数件に拡張 | A | 実プログラムの余地は最大 0.9%、多くは 0.2% 未満(2.5 節) | **見送り**。効くのは esprima のような形だけ | ZJIT は基本ブロック内の load/store 除去で `setivar` 5ms→2ms(YJIT 比)〔文献〕[Z1] |
| 14 | ループ不変のプロパティ読み取りと guard を外へ出す | A(レジスタキャッシュ前提) | 実ライブラリで該当する読み取りは 0〜0.3%(2.5 節) | **見送り**。bench の単純ループにしか現れない | cloison [C1]、LibJS の LICM [LB4]、Starling の carried fields |
| 15 | 合流点で一致する事実だけ残す(前向き解析の積集合) | A | 読み取り再利用の上乗せは全体の 0.2% 以下。型検査の余地は未計測 | 読み取りの再利用が目的なら見送り。型検査が目的なら別途計測が必要 | SafeJIT は 1 回目の生成で合流点の型を集め、2 回目に使う [SJ1]。抽象解釈型 baseline は平均でコード −12%、速度 +10%〔文献〕[AI1] |

**13、14 の余地**〔実測〕。同じ計算を、読み取りのままと、手で局所変数に移した形とで比べた上限値(`micro/load_reuse.js`)。
命令数は callgrind で測った 1 反復あたりの差分、時間は 1,000 万回の最良値(3 プロセスの差は 2ms 以内)。
`micro/load_reuse.js` が再現するのは時間だけで、命令数は同じ形の関数を 1 つずつ別 script にして測った。

| 形 | 命令数 | 時間 (ms) |
|---|---:|---:|
| `o.x` を 4 回 → 1 回 | 168 → 119 (−29%) | 84 → 60 |
| `o.x`, `o.y` を 2 回ずつ → 1 回ずつ | 168 → 133 (−21%) | 83 → 66 |
| `o.a.b.c` → ループ外で 1 回 | 102 → 60 (−42%) | 50 → 30 |
| `o.v = o.v + i` → 局所変数 | 90 → 60 (−33%) | 44 → 30 |

- 上限値であり、実装後の効果ではない。実プログラムでの出現回数は 2.5 節で数えた。
- 難所は失敗経路。いまは miss 時の helper が getter を実行し、他のプロパティを変え得るため、1 件しか保持できない。
  複数件にするには、miss した側を「再利用を仮定しないコード」へ合流させるか、区間を抜ける必要がある。
- 14 の最後の形(フィールドを局所変数として運ぶ)は、ループ内で他のコードが `o.v` を観測しないことの証明が要る。**最初は読み取り専用に限る。**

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
3. (完了)2.1-4 と 2.1-5(無効化の限定、cache の拡張)。効果は 2.6 節。
4. **機械語にとどまる範囲の拡張を最優先にする**(2026-12-28 の診断、[`APP_GAP.md`](APP_GAP.md))。実ライブラリでは、
   呼び出しごとの出入りの費用が JIT の利得を打ち消している。2.1-2 → 2.1-6(pinning → chain call)と 2.1-3(plan 拡張)が該当する。
   chain call は上流改変 0 行の別方式で実装した(APP_GAP 7 節)。生成コードの縮小とコンパイル費用の削減も実装した(同 8、9 節)。
   getter と `call`/`apply` の直接呼び出しも実装済み(同 10 節)。
   GC を越えてコードを残すことも実装済み(同 11 節)。
5. 2.1-1(レジスタキャッシュ)と 2.1-7(GC をまたぐ維持)はその後。前者の効果は長いループに限られる。
   2.2-13〜15 の読み取り再利用は、2.5 節の計測により見送る。

今回の環境では 2 割未満の時間差を判定できなかった。callgrind の命令数比較(1.2 節の注意を参照)を併用するのがよい。

### 2.5 プロパティ読み取り再利用の余地: 実プログラムでの計測 (2026-12-28)

インタプリタに計測用の追跡を一時的に入れ(コミットはしていない)、実行された `GetNamedProperty` のうち、
同じ frame 内の以前の読み取りで代用できたものを数えた。書き込み、呼び出し、getter で無効化し、値が実際に一致したものだけを数える。

- **直線**: 合流点で忘れる(2.2-13)。**合流越え**: ループ先頭でだけ忘れる(15 の上限)。**経路**: どこでも忘れない(BBV やピーリングも含む上限)。
- **全体比**: 1 回の再利用で 16 命令減るとし(2.2 節の micro から)、「経路」の回数を JIT 実行時の総命令数(callgrind)で割った見積もり。

| 対象 | 読み取り / 全 bytecode | 直線 | 合流越え | 経路 | うち同一箇所(ループ不変) | 全体比 |
|---|---:|---:|---:|---:|---:|---:|
| esprima (acorn を解析) | 31.2% | 14.7% | 18.0% | 18.1% | 0.0% | **1.13%** |
| acorn (lodash を解析) | 26.6% | 4.2% | 7.2% | 8.3% | 0.2% | 0.27% |
| prettier | 12.7% | 5.4% | 7.5% | 8.5% | 0.0% | 0.11% |
| uglify-js | 13.3% | 3.1% | 3.3% | 3.6% | 0.3% | 0.04% |
| typescript (transpile) | 5.4% | 3.2% | 5.3% | 5.3% | 0.0% | 0.03% |
| marked | 28.6% | 0.8% | 1.0% | 1.2% | 0.1% | 0.01% |
| lodash | 4.6% | 0.0% | 0.0% | 0.0% | 0.0% | 0.00% |
| realworld: treeTraversal | 20.0% | 11.1% | 11.1% | 11.1% | 0.0% | 0.53% |
| realworld: jsonTransform | 13.8% | 8.2% | 8.2% | 16.4% | 0.0% | 0.22% |
| realworld: ほか 11 件 | 0〜33% | 0.2% 以下 | 0.2% 以下 | 0.2% 以下 | 0.0% | 未計算(classInstances は 0.03%) |
| bench: propRead, protoRead, arraySum | 17〜33% | 0% | 0% | 99〜100% | 99〜100% | 未計算 |

- **ループ不変の読み取りは bench の単純ループにだけ現れ、実ライブラリにはほぼない。** bench の改善を根拠に 14 を採ると判断を誤る。
- 再利用を止める主因は呼び出し。呼び出しで無効化しなければ、値が一致する読み取りは 3〜38%(実ライブラリ)に増える。
  ただし多くはメソッド本体の読み取りで、正しく再利用するには呼び出し先の副作用を知る必要がある。
- 同じ frame に限った計測なので、インライン展開後に caller と callee の間で共有できる分は含まない。
- 対象のライブラリは npm の配布物を各 1 回実行した。入力は 1 種類ずつで、網羅的ではない。

**副産物: 現行の CSE(d0d175a、`cse_reads`)は一度も当たらない。** キーに使う cache index を、bytecode 生成器が読み取り箇所ごとに
新しく割り当てるため、`o.x + o.x` でも一致しない。命令数も `o.x + o.y` と同じだった(92.6 / 反復)。
キーを名前の定数番号に変える 2 行の修正を試したが、esprima の時間に差は出なかった。
有効にすると getter の実行回数を守る検証も必要になるため、直すより**この死んだコードを削除する**ほうがよい。未対応。

### 2.6 実ライブラリでは JIT がインタプリタより遅い (2026-12-28)

2.5 節と同じライブラリを 6 回繰り返した合計時間(ms、3 回の中央値)〔実測〕。版は jit/perf d2d08bd(JIT は bd30986 と同一)、jit/integrated 68fd83b。

| 対象 | perf interp | perf jit | integrated interp | integrated jit |
|---|---:|---:|---:|---:|
| acorn | 2425 | 3041 | 1486 | 1395 |
| esprima | 1343 | 1395 | 1244 | 1336 |
| lodash | 5022 | 6833 | 4677 | 5214 |
| marked | 306 | 349 | 147 | 203 |
| typescript | 1309 | 2175 | 1363 | 1628 |

jit/perf の JIT 統計:

| 対象 | コンパイル回数 | 追い出し | 機械語に入った回数 | 1 回の滞在で進む bytecode 数 |
|---|---:|---:|---:|---:|
| typescript | 7,155 | 6,635 | 141 万 | 35 |
| acorn | 864 | 0 | 212 万 | 26 |
| lodash | 366 | 0 | 1,283 万 | 12 |
| marked | 131 | 0 | 11 万 | 20 |
| esprima | 57 | 0 | 1 万 | 2 |

- **typescript**: cache の上限 256 本が埋まり、コンパイルの 9 割以上が追い出しになっている。2.1-5 がそのまま対象にする現象。
- **acorn、lodash、marked**: 追い出しはないが、機械語での滞在が短く、出入りの費用を回収できていないと読める〔推定〕。2.1-3、2.1-6 が関係する。
- **esprima**: ほとんど機械語に入っていない。理由は未調査。
- jit/integrated では差が縮むが、acorn 以外はまだ JIT が負けている。移植だけで解消するとは言えない。
- `bench.js` / `realworld.js` は JIT が大きく勝つため、**この問題は現在のベンチでは見えない**。実ライブラリを常設ベンチに加える必要がある。
- 1 プロセス 0.3〜7 秒の計測で、さらに長く動くプログラムでの傾向は未確認。

**2.1-4、2.1-5 の移植後 (2026-12-28、jit/perf)**〔実測〕。時間は 5 回の中央値(ms、uglify と typescript などは 6 回反復の合計)、
命令数は 1 回実行の callgrind(百万)。移植前後を交互に実行した。上の表とは別の回の計測。

| 対象 | interp | 移植前 | 移植後 | 命令数 interp | 移植前 | 移植後 |
|---|---:|---:|---:|---:|---:|---:|
| typescript | 1234 | 2280 | 1711 (−25%) | 3827 | 5059 | 4463 (−12%) |
| acorn | 2403 | 2804 | 2841 | 2785 | 3607 | 3145 (−13%) |
| uglify-js | 1461 | 1695 | 1642 | 2365 | 2586 | 2379 (−8%) |
| prettier | 172 | 250 | 230 | 1683 | 2163 | 1950 (−10%) |
| marked | 297 | 346 | 308 | 532 | 600 | 580 (−3%) |
| `bench.js` | 1131 | 260 | 256 | — | — | — |
| `realworld.js` | 2783 | 1050 | 1020 | — | — | — |

- typescript のコンパイルは 7,331 → 1,047 回、追い出しは 6,811 → 0 回。cache の最大使用は 592 本、3.4MB。
- 時間の計測は回ごとに 1〜2 割動く。typescript 以外の時間差は判定できず、命令数で確認した。
- **どの実ライブラリでも、まだインタプリタより遅い。** cache 不足は解消したので、残りは出入りの費用と、短い関数の早すぎるコンパイルが疑わしい。
- 関数の閾値を 64 → 1024 にすると、命令数がさらに 3〜6% 減った(環境変数での試行)。integrated は 128 本を超えたプログラムにだけ
  高い閾値を使う(18ef359、1bb2ba6)。これは未移植。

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
| 4 | **Rust handler から stencil を抽出**(copy-and-patch) | 意味定義が 1 本になる。コンパイル速度は現状約 9µs なので利得ではない | rustc 出力の relocation とレジスタ規約が不安定。TPDE 論文の比較では copy-and-patch のコードは LLVM -O0 より 2.38x 遅い [TP1]。go-quickjs は handler を写す方式を実装後に置き換えた [G2]。cloison は成功したが、handler とは別に JIT 専用の stencil を書いている [C1]。詳細は ENGINE_ANALYSIS 2.3 |
| 5 | **interpreter からの meta-compile**(Druid 型) | interpreter の平均 2x、手書き JIT の 0.7x。約 60 箇所の注釈で済んだ例〔文献〕[DR1] | 現在の手書き JIT(約 4〜7x)より**遅くなる**公算。cold opcode の補完用途に限る |
| 6 | **weval 型の部分評価** | SpiderMonkey interpreter で 2.17x〔文献〕[WE1] | 対象は Wasm。x86-64 native に同等の道具がない |
| 7 | **tail-call dispatch**(`become`) | interpreter 高速化。VM 比で x86 の Fibonacci 4.70→3.23、Mandelbrot 264→175〔文献〕[TC1] | nightly 限定。本リポジトリは stable 1.100.1 固定。Wasm では逆に大幅悪化。cloison は `become` の interpreter で Octane 7,697(同じ表の V8 Ignition は 5,669)〔文献〕[C1] |
| 8 | generator/async の continuation を JIT 入口にする | LibJS は ARES-6 Basic −50%〔文献〕[LB3] | 中断 frame の配置共有。現状 generator は対 interp 1.1〜1.3x〔実測〕 |
| 9 | 文字列 for-of の iterator 確保を省く | JSC で 1.06〜1.29x〔文献〕[W3] | interpreter、GC、exit すべてが sentinel 表現を理解する必要 |
| 10 | **GC をまたぐ生値の機械的な検出**: 確保し得る関数をまたいで生の値を持てない型にする(cloison の `Fresh`)か、静的解析で検出する(SpiderMonkey の hazard analysis) | 速度は変わらず、正しさが上がる。cloison では約 50 件の実バグを発見、費用は micro で 1% 以内〔文献〕[C1]。この JIT でも同種の不具合が実際に出ている | 型で縛ると helper と VM の署名が広く変わる。解析方式なら改変は少ないが rustc の内部 API に依存する。**JIT helper だけを対象にする縮小版なら分類 A** |
| 11 | **JIT と interpreter の frame 状態の差分テスト** | 出力だけの比較より早い時点で食い違いを捕まえる。DUMPLING は V8 で 10 件発見〔文献〕[DP1] | frame 配置が共通(L0)なので、変換なしに比べられる。exit と safepoint でスロットを記録し、JIT なしの実行と照合する。テスト専用なら **分類 A** |

推奨は 1 → 2 → 3。10、11 は速度に影響しないため、並行して進められる。1 は挙動を変えずに入れられ、2 と 3 の土台になる。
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
| copy-and-patch / TPDE への置き換え | コンパイル約 9µs、公開 0.22µs で律速ではない。TPDE は SSA 入力が前提。JS での成功例(cloison)と撤回例(go-quickjs)の比較は ENGINE_ANALYSIS 2.3 |
| background compile | 1 回の生成が小さすぎる。LibJS のような重い最適化 tier 向け |
| huge page / code layout 最適化 | body は平均約 6KB、typescript でも総量 3.4MB で、iTLB 対策の優先度は低い。**ただし L1 命令キャッシュのミスは実ライブラリで 3.5〜9 倍に増えており、生成コードの縮小は見送りの対象から外す**(APP_GAP 3.5)。共通部分の一本化などを実装済み(同 8 節) |
| 閾値調整、早期コンパイル | 0〜128 で無感応、閾値 1 は悪化〔記録〕 |
| LRU による IC 並べ替え | SpiderMonkey での評価は「結果はまちまち」、最悪のサブテストは大幅悪化 [S1] |
| scalar replacement、世代別 GC | integrated で計測のうえ却下。再検討条件は同 NOTES の E2 |
| trace JIT、SSA 最適化 tier、多段化 | 方針で除外。CPython の trace 型 JIT も 3.15 時点で x86-64 +7〜8% [P1]。j8、go-quickjs の上位 tier、ecmar もこの分類 |
| 命令融合、dispatch 改善(ekuma、jswani-go、okojo、quickjs-rust など) | interpreter の dispatch を減らす技法。機械語では dispatch 自体がない |
| 型 feedback の記録削減 | Ř では記録に平均 1.2x の費用がかかり、使われるスロットは平均 26%〔文献〕[TF1]。jit/perf の記録は interpreter の IC と呼び出し先の情報が中心で、演算ごとの型は記録しないため、削る対象が少ない。integrated の feedback vector を広げるときは、**使う場所を先に決めてから記録を足す** |
| 既存 interpreter を Wasm 化して trace JIT にかける | QuickJS で変更 27 行、最大約 6x だが 36 例中 17 例は native に届かない〔文献〕[WT1]。Wasm 実行系の同梱が前提 |
| script context の mutable heap number | Brimstone の double は Value に直接入り、heap 確保がないため対象外 [V3] |

## 6. 調査の限界

- 本文を読んだもの: arXiv 論文 12 本のうち主要な節、LibJS の PR、Boa の議論、YJIT の PR。
  V8、JSC、YJIT、Erlang、CPython、go-quickjs、SpiderMonkey の記事・論文は Parallel の抜粋取得で確認した。
- 読めなかったもの: WebKit bug 277992(適応型 DataIC)は表題のみ、JSC megamorphic cache の 2023 年コミットは 403。
- 2026-12-28 の追加分: 13 エンジンはリポジトリを取得して文書と関係箇所を読んだ(実行はしていない)。
  ECOOP 2026 の型 feedback、SafeJIT、DUMPLING、SBBV、JSSST 2026、ZJIT の記事は、本文の抜粋で確認した。
- 要旨だけのもの: CGO 2026 の抽象解釈型 baseline(HAL と出版社の両方で本文を取得できず)、arXiv 2612.35530。
  表題だけのもの: 「Understanding and Finding JIT Compiler Performance Bugs」(取得できず)。1 章の性能バグと主題が近く、読む価値がある。
- 検索には標準検索、Parallel、TinyFish を併用した。網羅的な文献調査ではない。
- 2.5 節の全体比は、1 回あたり 16 命令という micro の値を使った見積もりで、実装しての計測ではない。
- 〔記録〕の値は integrated の環境・版での計測。jit/perf に移したときの効果は再計測が必要。
- Windows は今回検証していない。

## 7. 出典

- [AI1] Are Abstract-Interpreter Baseline JITs Worth It? (CGO 2026、要旨のみ) — https://www.computer.org/csdl/proceedings-article/cgo/2026/11395197/2elc0WAnquc
- [B1] Simple and Effective Type Check Removal through Lazy Basic Block Versioning — https://arxiv.org/abs/1411.0352
- [B3] Static Basic Block Versioning (ECOOP 2024) — https://drops.dagstuhl.de/storage/00lipics/lipics-vol313-ecoop2024/LIPIcs.ECOOP.2024.28/LIPIcs.ECOOP.2024.28.pdf
- [B2] Interprocedural Type Specialization of JavaScript Programs Without Type Analysis — https://arxiv.org/abs/1511.02956
- [C1] cloison f09b77e — https://github.com/cesar-kunz/cloison
- [D1] Deegen: A JIT-Capable VM Generator for Dynamic Languages — https://arxiv.org/abs/2411.11469 (PACMPL 2026: https://dl.acm.org/doi/10.1145/3798246)
- [DP1] DUMPLING: Fine-grained Differential JavaScript Engine Fuzzing (NDSS 2025) — https://www.ndss-symposium.org/wp-content/uploads/2025-1411-paper.pdf
- [DR1] Meta-compilation of Baseline JIT Compilers with Druid — https://arxiv.org/abs/2502.20543
- [G1] go-quickjs v0.48.0 — https://github.com/go-quickjs/go-quickjs/releases/tag/v0.48.0 (設計: https://github.com/go-quickjs/go-quickjs/blob/main/docs/jit-design.md)
- [G2] go-quickjs 6bca812 の `docs/jit-design.md` — https://github.com/go-quickjs/go-quickjs/blob/6bca812/docs/jit-design.md
- [H1] The False Lead of Optimizing Inline Caches — https://arxiv.org/abs/2502.20547
- [L1] LuaJIT `lj_opt_loop.c` — https://docs.rs/crate/wmlua-src/0.1.1/source/luajit2/src/lj_opt_loop.c
- [LB1] LibJS JIT: https://github.com/LadybirdBrowser/ladybird/pull/12592 , https://github.com/LadybirdBrowser/ladybird/pull/12594 , https://github.com/LadybirdBrowser/ladybird/pull/12595
- [LB2] LibJS JIT 既定有効化(主スレッド命令数 −53.5%) — https://github.com/LadybirdBrowser/ladybird/pull/12613
- [LB3] LibJS generator の JIT — https://github.com/LadybirdBrowser/ladybird/pull/12767
- [LB4] LibJS JIT architecture — https://github.com/LadybirdBrowser/ladybird/blob/master/Libraries/LibJS/JIT/ARCHITECTURE.md
- [P1] What's New in Python 3.15 — https://docs.python.org/3/whatsnew/3.15.html
- [R1] SquirrelFish Extreme — https://webkit.org/blog/214/introducing-squirrelfish-extreme
- [R2] V8 RegExp architecture — https://github.com/v8/v8/blob/main/docs/regexp/architecture.md
- [R3] Improving V8 regular expressions — https://v8.dev/blog/regexp-tier-up
- [S1] On Policy Decisions of Polymorphic Inline Caches — https://webdocs.cs.ualberta.ca/~amaral/thesis/NathanHendersonMSc.pdf (概要: https://dl.acm.org/doi/abs/10.5555/3615924.3615936)
- [S2] CacheIR: The Benefits of a Structured Representation for Inline Caches — https://bernsteinbear.com/assets/img/cacheir.pdf
- [SJ1] SafeJIT: A Speculating JIT Engine Verified Down to the Machine Code — https://arxiv.org/abs/2611.28436
- [T1] Whose baseline compiler is it anyway? — https://arxiv.org/abs/2305.13241
- [TC1] A tail-call interpreter in (nightly) Rust — https://www.mattkeeter.com/blog/2026-04-05-tailcall/
- [TF1] Characterizing Type Feedback in Just-In-Time Compilation (ECOOP 2026) — https://drops.dagstuhl.de/entities/document/10.4230/LIPIcs.ECOOP.2026.16
- [TP1] TPDE: A Fast Adaptable Compiler Back-End Framework — https://arxiv.org/abs/2505.22610
- [V1] Short builtin calls — https://v8.dev/blog/short-builtin-calls
- [V2] Sparkplug — https://v8.dev/blog/sparkplug
- [V3] Turbocharging V8 with mutable heap numbers — https://v8.dev/blog/mutable-heap-number
- [W1] JSC pre-generated handler IC thunks — https://github.com/WebKit/WebKit/pull/84791 , https://github.com/WebKit/WebKit/commit/d4f5ee762996457ca62432a9ef08f7ccf35b850d
- [W2] JSC private field megamorphic IC — http://webkitweekly.com/report/2026-W47/commits/567d5ec90f
- [W3] JSC String iteration without JSStringIterator — http://webkitweekly.com/report/2026-W39/commits/5330149c55
- [WE1] Partial Evaluation, Whole-Program Compilation — https://arxiv.org/abs/2411.10559 (PACMPL 2025: https://dl.acm.org/doi/10.1145/3729259)
- [WT1] 既存インタプリタを Wasm 化して trace JIT にかける方式(JSSST 2026) — https://jssst.or.jp/files/user/taikai/2026/papers/3b-2-R.pdf
- [Z1] How ZJIT removes redundant object loads and stores — https://railsatscale.com/2026-03-18-how-zjit-removes-redundant-object-loads-and-stores

その他に確認したもの: Extending BBV with Typed Object Shapes (https://arxiv.org/abs/1507.02437)、
Copy-and-Patch (https://arxiv.org/abs/2011.13127)、YJIT 3.4 (https://railsatscale.com/2025-01-10-yjit-3-4-even-faster-and-more-memory-efficient/)、
SpiderMonkey の rooting hazard analysis (https://firefox-source-docs.mozilla.org/js/HazardAnalysis/index.html)、
Boa の Cranelift 試作 (https://github.com/boa-dev/boa/discussions/4487)。Boa の試作は NavierStokes 2.16x の一方で
RayTrace 0.86x・EarleyBoyer 0.91x と悪化しており、helper 呼び出しが増えると JIT が負ける点は、修正前の 1.2 節と同じ構図になる。
