# Muse による JIT 作業・調査記録 (2026-12-18〜2026-12-28)

対象: `jit/perf` と `jit/integrated`。このファイルは、Muse(もこもこ)が
担当した実装・測定・調査を時系列にまとめたものである。詳細な生記録は
[`NOTES.md`](NOTES.md)、実ライブラリで JIT が負ける理由の診断は
[`APP_GAP.md`](APP_GAP.md)、手法サーベイは
[`TECHNIQUE_SURVEY.md`](TECHNIQUE_SURVEY.md) を参照。

**帰属について。** ここに挙げるのは、原則として author が `muse` の
コミットと、Muse が実施した測定・調査である。`Claude` / `Codex` /
`k81c` 名義のコミットは Muse の作業ではないので、関係する場合にだけ
「他担当」「ユーザー側」として触れる。初期の `jit/perf` には、Muse が
実装して `k81c` 名義で記録されたコミットも混ざるため、帰属が曖昧な
箇所は断定しない。

**数値について。** 実行環境(VM)は CPU throttling が大きく、絶対値は
時間帯で drift する。以下は各時点の interleaved / median 測定の記録で、
異なる日の絶対値をそのまま比較してはいけない。比率も同一フェーズ内の
A/B でのみ有効である。Windows は一貫して msvc 型検査までで、
**link / runtime は未検証**である。

## 0. 結論の要約

1. **小さな bench では大きく勝ち、実ライブラリではまだ負ける。**
   内部 bench は interp 比で `jit/perf` 4.72 倍、`jit/integrated`
   6.82 倍まで伸びた。一方 V8 Web Tooling Benchmark では、修正・改善を
   重ねても geomean 0.78 runs/s で、main インタプリタ 0.90、
   Node 9.75 に届いていない(2026-12-25 時点)。
2. **支配項は移り変わった。** 初期は admission 税と IC 不在、次に
   call 境界、実バンドルでは code cache thrash、次に admission の
   積極性と固定サイズ表の衝突、最後は call/property 境界と
   interp/builtin の密度である。「hot code をもっと投機する」系の
   手法は、thrash 解決後は大半が的を外すようになった。
3. **正しさのバグを複数、実測から見つけて直した。** store の脱落、
   chain construct フラグ漏れ、IC kind bit 未検査、stale argv 読み、
   allocation 越しの生値再読など。いずれも silent wrong-result か
   hang / segfault で、回帰テスト付きで修正した。
4. **棄却も記録した。** 多段最適化、trace JIT、SSA tier、direct link
   の既定化、scalar replacement、generational nursery、hotpath-rs の
   依存化、return-value prediction などは、測定または概念 gate で
   見送った。

## 1. 前提と制約

- 開始は 2026-12-18。`jit/baseline`(`8daae92b`)を clone し、
  JIT パフォーマンス改善を担当した。
- `jit/perf` の制約: インタプリタは基本そのまま(フックのみ)、
  JIT 側のアプローチを徹底する。JIT→インタプリタに新しいパスや
  プロパティが要る改善は実装せず提案のみ。原側ファイルの改変を
  増やさない(別ファイル追加は可)。**多段最適化は入れない。**
- 2026-12-22 に第二の branch `jit/integrated` を切り、こちらでは
  upstream 追随が可能な範囲で VM 自体の大規模改変を許容した。
  この緩和は integrated のキャンペーン用で、perf の制約は
  解除されていない。
- 作業は k81c の内側のみ。push は毎回ユーザーの明示指示を受けてから
  行い、`git ls-remote` で確認した。
- 実験の規則は Pros のみ残すこと。実装して測り、勝てば残し、
  負ければ捨てて報告する。counter や gate の PASS は keep の理由に
  ならず、測定が決める。

## 2. jit/perf 初期 (2026-12-18〜19)

baseline JIT は Windows 専用だったため、まず Linux x86-64 で
`extern "win64"` helper により有効化した(`29973c53`、生成バイト列は
不変)。bench.js の初期値は interp 2720ms / jit 2474ms(1.10 倍)で、
call 系は 2〜4 倍**遅かった**。fib は JIT に入らないのに 2 倍遅く、
per-call の warmup / rejected 検索が原因と分かった。

初日 29 コミットで入れた主なもの:

- admission 表・cooldown mirror・budget slice、cold stub の outline、
  SMI 列の slim 化
- double 演算・Neg/LogNot・tag 分岐の inline
- 名前付きプロパティ read/store の IC(2-way → 4-way)、dense index、
  scope slot / 定数表、SMI remainder、length IC、flat string index
- iterator / global / charCodeAt / typeof の IC、shape transition
  store、dense IteratorNext、Array push、Math inline
- dispatch 側の admission verdict cache と OSR/return 判定

結果は bench TOTAL interp 1987 / jit 928(**2.14 倍**)。
残る負けは callLoop / closureLoop / methodCall で、直接リンクは
測っても負けるため opt-in のままにした。

## 3. 研究ラウンドと手法探索 (2026-12-19)

copy-and-patch、一般 JIT(Sparkplug、JSC、SpiderMonkey CacheIR、
YJIT、PHP、LuaJIT、HotSpot、.NET)、startup/publication の
3 方向を並行調査した。結論は publication が compile を支配する
ことだった(生成約 14µs 対 publication 約 24µs)。

実装して残したもの:

- **dual-mapped code arena**(Linux memfd の RW/RX 二重 view、
  後で Windows section object にも抽象化)。publication 中央値
  24.4µs → **0.22µs**。RW alias により公開済みコードの
  in-place repatch が mprotect なしでできるのが後の要になった
- budget strip-mining(純粋な直線列を最大 32 で区切り、guard exit で
  未実行分を正確に返金)
- 8-way read/store IC + megamorphic fill(インタプリタの polymorphic
  cache は 4 で永久に Failed になる)。8-shape read 約 300 → 57ms、
  store 約 520 → 46ms
- helper constant pool(`call [rip+disp32]`、12 → 6 バイト)
- opt-in persistent cache(既定 off。FNV は破損検出であって署名では
  なく、cache dir への書き込み権限はコード実行と等しい)
- known-type / known-immediate facts(LBBV-lite。合流点と helper で
  破棄)、IC-seeded versioning、supernode 融合(compare-branch、
  即値演算、shape 先行 IC 検査)
- guard repatching + shadow flip(own-property prelude の miss jump を
  8-way IC walk へ反転)。guard のみで flip なしは poly8 で壊滅的
  だった。proto/external prelude への拡張は単相を遅くして棄却
- garuby / Optcarrot の類推から dense store、jump threading、
  property-read CSE、dead pure-write elimination
- continuation-linked call IC、loop register contract(限定的)、
  shared exit stubs、arena coalescing、batched persistent container

棄却したもの: 多段/tiering、trace JIT、SSA tier、background
compilation、AOT、quickening、method-call 融合、隣接 dest
forwarding、threshold 引き下げ / prior-seeded 早期 compile
(threshold 1 は大幅に悪化、warmup 64 を維持)、direct link の
既定化(frame push が支配的で、境界を速く渡るより境界を消す方が
正しい、というのが call 境界分析の結論)。

この時期の議論で残した結論:

- **lookahead**: 入力側の投機的 lookahead には前例があるが、
  出力側の return-value prediction + rollback は JS JIT の製品前例が
  ない。後に単一 thread では side effect を巻き戻せず概念 gate で
  不合格と判定した(純粋 leaf は inline plan で済んでいる)。
- **型 prior**: mainstream は feedback + guard/fallback で、V8 が
  hard-code するのは表現 lattice と遷移方向であって意味型ではない。
  prior は emission 順序に置き、早期特殊化は試して棄却した。
- **shadow**: dual-mapped arena の repatching が固有の lever で、
  guard repatching + shadow flip 以外の shadow 案は headroom が
  なかった。

## 4. call 境界: inlining と callback fusion (2026-12-19〜21)

call 境界の A+B+C 投機的 inlining(小さい callee、identity / shape /
SMI / TDZ guard、side effect 前に miss して helper へ、deopt なし)で
bench TOTAL 890 → 677、callLoop 89 → 13、methodCall 69 → 10、
closureLoop 74 → 9 になった。後に double/Rem/Div plan op、arg-prop
get、多 this-prop(最大 4、this-store 遅延)、StringMethod、
builtin-IC call op、再帰 inline plan(native re-entry、fib 2.08 倍)
へ拡張した。

callback fusion は設計文書([`CALLBACK_FUSION.md`](CALLBACK_FUSION.md))
を先に書き、Phase 1 map、Phase 2 filter/forEach/reduce/reduceRight/
some/every/find/findIndex、budget refill safepoint、Phase 3 sort
comparator stub(Rust merge driver + 生成 stub、sortObjects parity →
398ms)、Map/Set forEach まで実装した。species checking は JIT 側で
再現する方針をユーザーが選び、resume helper は hole / mutation /
budget / miss 時に Rust ループで継続し再実行しない。

realworld bench(13 kernel)を 2026-12-19 に作った。初期値は
interp 5121 / jit 4870(**1.05 倍**)で、純計算の約 2.9 倍と対照的に
builtin / allocation 支配が露わになった。以後のラウンドは
closureHandlers、arrayPipeline、sortObjects、mapSetOps、
stringProcess、classInstances、numberFormat/regexMatch、
templateLiteral、treeTraversal、destructuringSpread を順に攻めた。

この時期に踏んで直したバグの型:

- **handle 蓄積**: 生成コードから呼ばれる helper は
  `JitHelperHandleScope` で 1 回ごとに scope しないと handle が
  積み上がり、無関係な後続 kernel を遅くする(sort stub で約
  604k handle、treeTraversal が in-suite 0.56〜0.67 倍)。
- **allocation 越しの生 Value**: raw Value / pointer を allocation・
  GC・JS call 越しに保持しない。root して再導出する。短い flat
  concat で segfault を作り、監査で同型をさらに 10 件直した。
- **label の取り違え**: dynamic label を local label に変えたため、
  fusion driver のない関数が `finalize()` に静かに失敗して
  一切 compile されなくなった(stats mode では隠れた)。
  propWrite 82 → 19ms に戻るまで気づかなかった。

`jit/perf` の到達点(2026-12-22、`dc9a4bd1`): bench TOTAL
interp 1898 / jit **402(4.72 倍)**、realworld interp 5009 / jit
**1924(2.60 倍)**。弱いのは objectAlloc 1.20 倍、jsonTransform
1.16 倍、regexMatch 1.22 倍、numberFormat 1.28 倍。
templateLiteral と callbackPipeline の in-suite での sub-parity は
heap/GC 状態の影響で、standalone では勝つことを確認済み。

測定基盤(`jit-bench/`)は 2026-12-22 に repo へ入れた
(bench.js、realworld.js、runner、micro 約 125 本、NOTES ほか)。

## 5. jit/integrated キャンペーン (2026-12-22)

`cc8b3fed` から切り、survey には quickjs-JIT と expo/ibex を
ユーザーの指示で追加した(profitability admission は quickjs-JIT、
PGO recipe と inline allocation / generational bump の裏付けは
ibex から)。29 コミットで入れた主なもの:

- JSON fast path、lazy な length/name/prototype
- seeded hash + single-probe Map/Set
- occupancy ベースの heap growth(RSS 219 → 76MB)と PGO recipe
- GC を生き延びる identity(weak-table repair)
- register pinning + native-entry cache、epoch words + repatching v2
- inline bump allocation(object/closure/array/scope/string)
- chain calls(生成コードでの frame push + builtin callback entry)、
  chain construct
- multi-slot register cache、inline plan 拡張(poly / scope-store /
  CallArg / loop / mutual)
- elements-kind lattice、segmented/sliced string
- feedback vector + profitability admission
- numeric sort/join、compiled-regexp cache、for-in enum cache、
  TypedArray sort の raw slice(counting/radix/total-order)

棄却: scalar replacement(天井約 2%)、generational nursery
(heap policy 修正後は不要)、Cranelift/SSA、多段最適化、AOT、
pointer compression、refcount、closure+scope の合体 allocation
(GC forwarding 下で unsafe)。

到達点(非 PGO): bench interp 1876 / jit **275(6.82 倍)**、
realworld interp 4310 / jit **1151(3.74 倍)**、全 kernel が
parity 以上。PGO は interp/helper 経路を大きく助け
(realworld jit 1150 → 1007、−12.4%)、生成コード kernel には
あまり効かなかった。検証は JIT integration 128/128、core 24/24、
correctness micro 34 本 GC-stress 通過、Windows 型検査 pass。

## 6. V8 Web Tooling Benchmark と意味論バグ (2026-12-24〜25)

実バンドルでの測定として V8 Web Tooling Benchmark v0.5.3 を
同一マシン・同一バンドル・既定フラグで測った(Brimstone のみ
`--jit` 明示)。Node v24.22.1 は 18/18 完走で geomean
**9.75 runs/s**、Bun 1.4.4 はバンドルを parse できず即失敗、
Brimstone integrated は **12/18 で未完走**だった。main
インタプリタ単独は 18/18 完走で **0.90 runs/s**。つまりこの
ベンチでは JIT がインタプリタより遅く、完走もできていなかった。

失敗を追って直したバグ 3 件:

1. **prepack**(`e7169b57`): 動的文字列キー store の miss が nested
   dispatch 内で `PreflightMiss` を返したとき、retry せず次の pc
   から再開していたため store が静かに捨てられていた。最小再現で
   期待 800 に対し integrated 670、jit/perf でも 528。integrated
   由来ではなく JIT 既存バグで、perf へも cherry-pick した。
2. **lebab**(`c1ff6090`): chain construct のフラグ(bit 63)が
   `chain_last_slot` に漏れ、次の通常 chain call の return が
   construct セマンティクスを誤適用して boolean が undefined に
   化けていた。estraverse の `isNode` が falsy に読め、hoist
   traverse が変数を登録できなかった。「通過」していた run の
   スコアは部分未変換で無効だった。chain construct は integrated
   固有なので perf は無関係。
3. **IC kind bit**(`1e51023a`、perf へ `a7da1fe7`): object 用 IC
   walk が primitive receiver entry の kind bit31 を検査しておらず、
   polymorphic 化後に Number.prototype / Boolean.prototype 自身が
   receiver になると shape ポインタ bits を Value として返した。
   silent wrong-result で型混同にもなりうる。兄弟 walk を全監査し、
   他は安全と記録した。

修正後は 3 run とも 18/18 完走、geomean **0.68 runs/s**。
完走するようにはなったが、main インタプリタ 0.90 より遅いまま
だった。出力の正しさは standalone の出力総量を Node/interp と
照合して確認した(完走とスコアだけでは、仕事を落として速く
見える場合を検出できない)。

## 7. code cache thrash と admission (2026-12-25〜26)

なぜ JIT がインタプリタより遅いのかを profile した結果、主因は
**code cache thrash** だった。cache 上限 256 body に対して
threshold を越える関数が数千個あり、compile → evict → 再 warmup →
再 compile を繰り返す。typescript は compiles 60,774 回・生成
5.17s で exec gap の約 95% が compile。source-map だけ compiles
188 < 256 で勝っていたのが傍証である。guard exit、IC miss
(約 1.3%)、GC clearing は犯人ではなかった。

修正 1+2:

- **修正 1**(`509b97f7`): evict 後の再 compile 価格を feedback に
  永続化(初回 16 倍、以降倍々、上限 1024 倍)。resident 判定の
  bloom filter が大規模プログラムで飽和し re-earn が静かに skip
  されていたのも主因の一つで、exact 化した。credit 枯渇時の
  defer は 2 倍 → 8 倍。
- **修正 2**(`ee48e22e`): code cache 256 → **4096 bodies**、
  48MiB byte budget、eviction は clock 方式で amortized O(1)、
  guard patching は code-id index で O(1)。

フルベンチ 1 run で 18/18、geomean **0.78**(修正前 0.68)。
typescript 0.51 → 1.16(compiles 60,774 → 1,772)、terser
1.09 → 1.47、prepack 0.70 → 1.04。main-interp 0.90 には
届かず、Node とは約 12.5 倍差。RSS peak は約 1.57GB に増えた。

続く細粒度 profile(117 runs)で次の支配項が見えた:

1. 関数エントリ admission が大規模プログラムに積極的すぎる
   (16〜64 calls。OSR-only で typescript 0.70 → 1.09)
2. direct-mapped 表の衝突(admission/IC 1024、alloc/call 512 対
   body cache 4096。拡大で terser +40%)
3. inline/fusion cap 128 sites と、成熟ごとの call table 全消去 +
   epoch bump
4. entry/exit・suppression 自体のコスト
5. store helper 経路と guard exit の裾

残した実装: 表の拡大(admission/IC 8192、alloc/call 4096)、
large-program watermark(128 compilations 超で admission を
8 倍、後に 16 倍に価格付け。小さいプログラムは従来通り)、
strkey/short-string 表の拡大、拡大した表の heap 確保化
(`Box::new([..; N])` が約 1MB を stack に積み debug テスト
スレッドを overflow させた実バグの修正)、plan 成熟 invalidation
の局所化(inline cap 128 → 1024 が払えるように)、validity-cell
resume、helper-density profitability gate。

helper-density gate は source-map を 1.005 → 0.915 と回帰させ、
toggle 切り分けで原因と確定してバーを厳格化し 1.035 まで
回復させた。2-way polymorphic chain slot で source-map は
1.005 → **1.26**、chain wide argc(8 → 64)で 12 引数 hot call が
70〜77ms → 20〜25ms になった。

棄却: inline cap 拡大の単独実施(成熟 eviction のコストが勝つ)、
trial overhead 調整、verdict cache 拡大、budget quantum 拡大、
admission 32 倍。いずれも中立か noise 範囲だった。

## 8. jshint と builtin/interp 密度 (2026-12-26)

jshint は対 Node 116 倍で、JIT 起因ではなかった(interp/jit とも
0.11)。候補 1〜7(charAt single-char cache + protocol bypass、
bind/bound 軽量化、sliced flatten 回避、interp 文字列 Add/
StrictEqual fast path、定数 computed key の named 化、exec/slice/
indexOf protocol bypass、定数配列 template clone)を全て実装しても
0.11〜0.12 のままで、真犯人は `Array.prototype.shift` が
inclusive 約 75% を占めることだった。パーサの lookahead キューが
トークン毎に generic プロトコルで shift していた。dense fast path
(`92045847`)で jshint は **0.11 → 1.33/1.44 runs/s**(`--jit`)、
interp 1.57。Node 12.85 とはまだ約 9 倍差である。

教訓は、候補リストの順位より profile の支配項が正しいこと。
候補 1〜7 はそれぞれ micro では勝ち、代表 workload も改善した
(typescript 1.28 → 1.31、source-map 1.27 → 1.46)が、jshint
本体は shift 一つで決まっていた。途中、IC walk の holder load
リネームミスによる segfault を bisect で特定・修正した。

残候補: unshift/splice dense fast path、小メソッド call 密度、
string index IC。

## 9. 論文・新規提案の再評価と P1 gate (2026-12-26)

実装例の少ない提案を現在の支配項で再評価した。前提が変わって
おり、compile や IC 命中率を狙う提案は天井が低く、残るのは
「admission を賢く / 境界を消す / interp を速く」系だけだった。

順位: 1) per-function feedback vector(狭い slice)、2) trial
inlining、3) direct chain-call native completion、4) interpreter
quickening(狭い slice)、5) Maglev-lite entry-fact variant
(前例なしの新規性はここだが天井は低い)、6) helper ABI 削減、
7) 型 prior は決着だが「profitability prior」転用は未試行、
8) register pinning は実装済みで残り小、9) copy-and-patch
shadow は判定済み、10) matrix は軸自体が陳腐化、11) validity-cell
済み、12) runahead は証拠なしで 1) に吸収、13) return-value
prediction + rollback は概念 gate で不合格。

P1 判定 counter を 1 build で投入し(`e17bfd56`、
`BRIMSTONE_JIT_P1=1` で env-gated)、4 提案を判定した:

- planless reject の dyn **70% が header_builtin**(528k)。
  reject は構造的で、feedback vector / interpreter-recorded
  inline sites は **FAIL・skip**。site cap も bind しない。
- trial demoted 83%。静的 feature の最良 threshold 精度 87.4% 対
  majority baseline 87.1% で分離不能。profitability prior は
  hard reject **FAIL**、pricing のみ PASS。
- chain native return 率は prepack 59%〜source-map 98%、throw は
  ほぼ 0。chain completion は counter 上 PASS。
- jshint の opcode histogram では JIT mode でも interp dispatch が
  63.6M 残存。quickening は narrow PASS / full FAIL。

gate を通って残した実装:

- **trial inlining narrow**(`209c0503`): 上限 straight-line
  24 → 40、loop 40 → 64、registers 8 → 16、新 plan op
  LogNot / GetComputed / shift。plan_ok sites は typescript で
  185 → 217。
- **profitability pricing**(`0ce8f593`): density の高い関数は
  hard reject せず feedback calls 4096(>1/2 は 16384)まで延期。
  prepack の churn 6656 回 → 30 回。

P3 chain completion は設計通り実装したが、広い形は resume hit
多数でも測定中立〜負(source-map 1.42 → 1.27)、狭い形はほぼ
発火せず、revert した。completed 系は通常の vm_return で既に
良く resume しており、cooldown 回避が負ける。

## 10. 未解明リスク 2 件の解明 (2026-12-26〜27)

P1 ラウンドで残った未解明リスク 2 件を追った。

1. **GetComputed ハング**(`51f6a2e5`): 原因は GetComputed では
   なく、書かれる引数の stale argv 読みだった。loop plan では
   2 周目以降も入口の argv を読み続け、ループ条件が変わらず
   budget refill でハングする。GetComputed は
   `while(i<n){s+=a[i];i++}` 型が初めて loop plan 化できるように
   なった引き金にすぎない。現行 HEAD でも GetComputed なしの
   fusion コールバックがハングすることを確認し、written_args の
   事前走査で全読みを shadow 経由にして制限 3 か所を解除した。
2. **jshint segfault**(`acbd9e7d`): P1 は無関係だった。
   `execute_generic_call` が確保する fast builtin の**後**に
   移動可能ヒープ上の `instr.dest()` を再読しており、moving GC
   後は古いアドレスを decode して dest が slot 0(saved-FP)に
   なりフレームを壊していた。呼び出し前に捕捉した
   `return_value_address` 経由で書く形に修正。small-cache
   124/124 clean。

あわせて hotpath-rs を隔離ワークツリーで実際に計装・実行して
評価した。生成 JIT コードは Rust 関数でないため既知の支配項
(admission、call/property 境界)がちょうど盲点になり、alloc は
jemalloc と衝突し、P1/TIMING/perf と重複する。**依存は
コミットしない**と判定した。

## 11. merge と perf 候補の port (2026-12-27)

他担当がリモート `jit/integrated` に builtin fast path、typed
array native 化、f.call/apply/getter inline、collection exit、
private elements / instanceof / native RegExp を入れていたため、
ローカル stack へ merge した。競合 3 件(jit.rs の union、NOTES の
append-append、charAt dispatch)は、charAt を A/B して native IC
先行 + builtin_op fallback で決着した(369ms 対 remote 形 462ms)。

再測で merge 相互作用バグを見つけて直した(`d9f3ae02`)。
sliced 文字列 matcher が親 flat 文字列 + offset/len を持つのに、
native RegExp hook が親だけを受け取り、sliced 入力を親全体に
対して match していた。offset/len を通して units を slice する
修正と回帰ケースを追加した。

perf 未 port 候補も取り込んだ。過程で実バグを 2 件修正した:
Map/Set の -0 キー正規化が統合側に無く Set iteration が -0 を
露出していた件(`21ed1f05`)と、disk cache の key が double 定数
だけ違う body(1.25 対 2.25)で共有されていた件。ファイル分割の
code motion は統合側レイアウトと乖離するため不採用、既に port
済みの 2 件は skip した(片方は slice offset/len 修正を壊す
危険があった)。

検証は release JIT integration 149 passed / 3 failed(既存の
timing-sensitive stats 3 件のみ)、core jit unit 28/28、micro
43 件全 pass、Windows 型検査 pass。内部 suite は noise 範囲で
回帰なし。

その後リモートは他担当・ユーザー側でさらに進んだ(sort comparator
NaN 修正、FinalizationRegistry、lint/format、code cache の perf
への port、survey と APP_GAP の更新など)。これらは Muse の
作業ではない。Muse 側では fast-forward と独立検証
(全 workspace `cargo test --release` 通過、sort の順序保持を
interp / `--jit` で確認)を行った。

## 12. 調査の型として残ったもの

繰り返し効いた検証の型をまとめる。

- **最適化経路が本当に動いているか証明する。** compile と
  finalize の成功を release で確認する。correctness test の通過は
  静かな interp fallback でも起き、stats/debug mode は壊れた経路を
  迂回して隠す。kernel が parity 以下に落ちたら noise より先に
  fallback を疑う。
- **benchmark の出力も検証する。** 完走とスコアだけでなく、出力
  総量や hash を interp / 参照ランタイムと照合する。仕事を落とす
  と速く見える(lebab の無効スコア)。
- **exit / preflight resume は操作を retry する。** 実行せずに
  戻る exit が次の命令から再開すると操作が静かに消える
  (prepack)。nested dispatch からも踏む。
- **詰めた保存 word のフラグ bit は復元前に消す。** フラグ付き
  variant の直後に通常 variant を置く形でテストする(lebab)。
- **polymorphic cache walk は全 entry の kind を見る。** key や
  shape だけでは別 kind が alias する(IC kind bit)。兄弟 walk
  まで監査する。
- **allocation 越しに生値を保持しない。** root して再導出する。
  identity bit も allocation 後に rooted source から読み直す。
  handle は helper 1 回ごとに scope する。
- **容量を決めた表は全部棚卸しする。** cache を拡大したら、
  admission / IC / call 表や membership filter が相対的に小さく
  なって静かに効かなくなる。admission 状態は body の外(feedback)
  に置く。拡大した表は heap に確保する。
- **compiles / evictions / entries per body をスコアと併記する。**
  eviction が compile 数に近い、body あたり entry が数回なら、
  compile 費用は償却されていない(thrash)。
- **standalone と in-suite の両方で測る。** 単体で速く suite で
  遅いのは heap 状態、handle 蓄積、cache 効果の兆候である。

## 13. 現在地と次候補

2026-12-28 時点の到達点:

| 指標 | 値 | 備考 |
|---|---|---|
| 内部 bench(jit/integrated) | interp 比 6.82 倍 | 2026-12-22、非 PGO |
| 内部 realworld(jit/integrated) | interp 比 3.74 倍 | 同上。PGO で jit −12.4% |
| Web Tooling geomean | 0.78 runs/s | 2026-12-25、thrash 修正後 1 run |
| main インタプリタ(Web Tooling) | 0.90 runs/s | 1 run、18/18 |
| Node(Web Tooling) | 9.75 runs/s | median of 3、18/18 |
| jshint | 1.33〜1.50 runs/s | shift 修正後。Node 12.85 |

未検証・未完のもの:

- Windows link / runtime(型検査のみ通過)
- Web Tooling の最新 HEAD での再測(thrash 修正後の 0.78 以降、
  admission・jshint・merge の改善は未反映)
- OSR admission の re-earn(typescript では OSR compile が全体の
  約 0.2% で無視したが、loop 重い大規模プログラムでは再訪)
- 監査で見つけた将来の容疑(plan-prototype cache の 16bit
  truncation、indexOf の `len as i32`、call-table meta の上限
  なし等)は NOTES に記録済みで未修正

次候補として残っているもの(順位は 2026-12-26 の再評価と
その後の survey 更新による):

1. 正しさの機械的検査: GC をまたぐ生値の検出、JIT/interpreter の
   frame 状態差分テスト。速度ではなく、実際に出てきた種類の
   バグを捕まえる方向
2. call/property 境界のさらなる削減(境界を消す方向。
   `APP_GAP.md` の「機械語にとどまれない」分析が現在の主診断)
3. interp/builtin 密度の削減(unshift/splice dense fast path、
   小メソッド call、string index IC)
4. per-function feedback vector の狭い slice、interpreter
   quickening の狭い slice
5. 長期では Maglev 級 SSA tier(ただし多段最適化は方針として
   入れないため、採否はユーザーの判断が要る)
