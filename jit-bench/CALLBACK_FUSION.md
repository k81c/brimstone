# G: 汎用 callback fusion 設計 (2026-12-20, design only)

制約: JIT側ファイルのみ (jit.rs / jit_bridge.rs / jit_state.rs /
direct_link.rs / 新規JIT側ファイル)、インタプリタ・original不変、
multi-levelなし、k81c外に出ない。今回は設計のみ、コード変更なし。

対象の現状数値: bench arrayMap ~262ms (interp parity、2000回 x
500要素 = callback 1M回)、realworld arrayPipeline jit 533 vs
interp 630、sortObjects 1323 parity、callbackPipeline 0.88x。
純計算ループは2.9xだが builtin callback 形状はほぼ parity。

## 1. 現状の実装 (inspection)

### builtin 本体は Rust、callback は call_object 経由で毎回 frame push
- `src/js/runtime/intrinsics/array_prototype.rs` (2042行) に
  map:832 / filter:373 / forEach:646 / reduce:1006 /
  reduceRight:1065 / some:1324 / every:308 / find_via_predicate:1869 /
  sort:1360 が Rust 実装 (`runtime_fn!`)。JS self-hosted ではない。
- 全メソッド共通形: `to_object` -> `length_of_array_like` (length
  snapshot) -> callable チェック -> (map/filter は
  `array_species_create`) -> ループ内で毎 iter
  `PropertyKey::from_u64` + `has_property` + `get` +
  `call_object(cx, callback, this_arg, &[value, index, object])`。
- `call_object` は `abstract_operations.rs:185` ->
  `VM::call_from_rust` (`vm.rs:2676`): safepoint、native guard、
  callable チェック、frame push、interpreter dispatch。callback が
  leaf でも1回ごとにこの往復を払う。これが境界コストの実体で、
  A+B+C inlining は builtin の内側に届かない。
- sort は `sort_indexed_properties:1905` が値を Vec に集め、
  `merge_sort:1989` (naive merge sort、再帰、Vec 確保多数) が
  `compare_array_elements:1937` 経由で comparator を
  `call_object` する。undefined は末尾、NaN 結果は Equal、
  結果は `to_number`。書き戻しは `set`、hole 分は末尾 delete。
  TimSort ではないので「sort アルゴリズムの安定性・比較順序」は
  現行 merge sort の比較列を再現すれば互換 (仕様上は比較順序自体
  は未規定だが、副作用のある comparator では観測可能)。

### species / result allocation
- `array_species_create` (`array_object.rs:243`) は
  `has_default_array_species_create:299` (同ファイル private fn)
  が真なら `array_create` 直行。判定は「proto が realm の
  ArrayPrototype」「own constructor なし」「Array.prototype の
  constructor が既定 (guard 付き)」「Array[Symbol.species] が
  既定 getter」。副作用なしで判定できるが private なので、
  JIT側からは直接呼べない (後述 blocker B1)。
- 非既定 species では constructor / @@species の get が user code
  を実行しうる。つまり prepare 段階で species 解決を済ませて
  から miss して generic を再実行すると副作用が二重になる。
  **miss は species 解決より前**に置くか、解決結果 (result array)
  を保持して resume するかの二択。

### dense 表現
- `DenseArrayProperties` (`array_properties.rs:437`): shape,
  len:u32 @+8, inline array data @+24 (既存 JIT inline が使う
  layout と同じ)。要素は汎用8バイト Value、hole は empty tag。
  capacity は allocation size から決まり、生成コードからは
  直接読めない (len は読める)。result array は capacity >=
  length で確保すれば store は無条件にできる。
- `is_fast_dense_array` (`array_object.rs:205`, pub): dense +
  extensible + length writable + proto chain が indexed property
  を intercept しない。JIT側から呼べる。

### 既存機構で再利用できるもの
- A+B+C inline plan: `analyze_inline` (`jit.rs:2365`) /
  `emit_inline_plan` (`jit.rs:2709`)。leaf <=24 instr、SMI 演算/
  bitwise/relational/forward jump/this-prop単一/scope/TDZ。
  「miss-capable 演算は最初の副作用より前」が解析で保証され、
  miss 時は call 全体を helper で再実行できる。
  **ただし Bin は SMI 専用** (`emit_inline_plan` の Bin/BinImm は
  load_smi + jo miss)。arrayMap の要素は double (i*1.5) で
  callback `x*2+1` は現 plan では毎回 miss する。filter の
  `x%3` (Rem) と reduce の double 累積も同様。**double/Rem 対応
  の inline 演算が前提条件** (emit_numeric_inline `jit.rs:1585`
  が double 分類+演算+正規化を持っているので、spill loc 版を
  作るのが自然)。
- builtin identity 認識: `is_builtin_function(value,
  RuntimeFunction::..., realm)` (`rust_runtime.rs:1117`)。
  push/charCodeAt/Math の IC fill が同型
  (`jit_bridge.rs:2551/2616/2660`)。RuntimeFunction には
  ArrayPrototype_map/filter 等が既にある
  (`rust_runtime.rs:211,224`)。
- call site 観測: `record_inline_site` (`jit_bridge.rs:2133`) が
  Call/CallWithReceiver の callee を数え、8回で plan 成熟 ->
  code cache 無効化 -> caller 再コンパイル。fusion plan も同じ
  site key (caller base, pc) に相乗りできる。ただし現状は
  callee = builtin (runtime function) なので analyze_inline が
  弾く。fusion では「callee が既知 builtin かつ argv[0] が
  leaf closure」を別途記録する。
- miss resume: NumericMiss / StoreMiss 型の cold block +
  effectful helper 1命令実行 + native resume。

## 2. 汎用骨格の設計 (推奨案: 案2の変形)

### 2.1 構成要素
1. **FusionSite 記録** (jit_state.rs): key = (caller base, pc)。
   内容 = method descriptor id、callback BytecodeFunction
   identity、callback InlinePlan (拡張版)、count、mature。
   GC で clear (既存 inline_sites と同じ)。上限・無効化回数も
   既存と同じ枠 (128 site / 32 invalidation)。
2. **MethodDescriptor** (jit.rs 内の静的表): メソッドごとの差分
   だけを持つ。
   - callback 引数形: (value,index,array) / reduce 系
     (acc,value,index,array) / sort (a,b)
   - thisArg 有無 (reduce/sort は undefined 固定)
   - 結果形: ResultArraySameLen (map) / ResultArrayAppend
     (filter) / Accumulator (reduce) / EarlyExitBool
     (some/every) / EarlyExitValue (find/findIndex) / None
     (forEach)
   - hole 政策: Skip (map/filter/forEach/reduce/some/every) /
     VisitAsUndefined (find 系は has チェックなしで get する:
     find_via_predicate:1879) / sort は gather 時に除外
   - 方向: forward / reverse (reduceRight)
   - species 要否: map/filter のみ
   - 初期値処理: reduce の no-initial (最初の present 要素探索)
3. **生成コード loop driver** (jit.rs): call site に
   identity guard 群 + ループ本体を展開する。
   - guard: method identity (function slotの runtime id は生成
     コードから読めないので、closure identity imm64 guard +
     fill 時に is_builtin_function で検証。push IC と同じ)、
     callback function identity (InlinePlan.function guard と
     同じ)、receiver が ArrayObject + dense + extensible +
     length writable、argc 形 (map/filter/forEach/some/every/
     find: 1 or 2、reduce: 1 or 2、sort: 1)。
   - prepare helper 呼び出し (下記) で result array 確保と
     状態初期化を行い、状態を caller frame の scratch slot 群
     (dest slot + argv slot 群を流用。argv は call 後 dead) に
     置く: result Value、src Value、index、length snapshot、
     accumulator / result_index。
   - ループ: index < length_snapshot の間、src dense ptr と
     len を毎 iter 再読して検証 (callback の scope/this-prop
     store が src を変異しうるため)。要素が empty (hole) なら
     descriptor の hole 政策。要素を callback 引数 slot へ、
     InlinePlan 本体を展開、結果を descriptor に従い
     result dense へ直接 store / accumulator 更新 / early exit。
   - budget: iter ごとに固定 charge (callback instr 数 +
     driver 分) を edx から引き、尽きたら状態を slot に残して
     budget exit -> 次 entry で…ではなく、**budget 切れは
     resume helper へ** (下記)。segment 再 entry でループ途中
     から再開する機構は現状ないため、残りは Rust driver が
     引き継ぐのが単純。length が大きい場合に後半が Rust
     ループになるが、callback は call_object 経由に戻るので
     長大配列では利得が頭打ちになる。対策は budget を
     「iter 数 x charge」で先に確保し、不足分だけ helper
     resume に回すか、driver 内で budget refill のための
     safepoint helper を挟む (GC 可能点として状態 slot が
     root になっている必要がある。状態は frame slot の Value
     なので root として有効)。
4. **prepare / resume helper** (jit_bridge.rs):
   - `jit_fusion_prepare`: guard の Rust 側検証 (species 既定
     判定、is_fast_dense_array、callback callable、thisArg
     形)、result array 確保 (map: length 分 capacity、
     filter: length 分 capacity で len=0 から append)、状態
     slot 初期化。miss なら何も副作用なく generic call へ。
     species が非既定なら miss (user code を実行しない)。
   - `jit_fusion_resume`: ループ途中の状態 (index, result,
     accumulator, length snapshot) から、残りを意味論通りに
     Rust ループ + call_object で完遂する。mid-loop miss
     (hole 化、src が sparse 化、callback 本体の SMI miss、
     budget 切れ) は全部ここへ合流する。**これが設計の要**:
     miss 前に副作用があっても、状態が materialize されて
     いれば再実行ではなく継続で済む。InlinePlan の
     「miss は副作用前」制約は callback 1回分の中だけ守れば
     よく、ループ全体では不要になる。

### 2.2 意味論の守り方 (メソッド共通)
- **length snapshot**: prepare 時に dense len を snapshot。
  callback が push しても snapshot 外は訪問しない (仕様通り)。
  shrink したら len 再読で検出し、以降は resume helper が
  has/get 意味論で処理 (hole として skip 等)。
- **hole**: dense empty tag を毎 iter チェック。Skip 系は
  次へ。ただし proto に indexed property があると hole でも
  has_property が真になる。prepare で is_fast_dense_array
  相当 (proto chain が intercept しない) を検証し、ループ中
  の proto 変異は… callback が Array.prototype に indexed
  property を生やすと観測可能に変わる。厳密には毎 iter の
  proto guard が要るが、現行の dense inline (IteratorNext 等)
  も同種の割り切りをしているか要確認。安全側は「callback
  plan に scope/this-prop store がある場合は proto validity
  guard を毎 iter チェック、純粋 plan では prepare 時のみ」。
  validity guard の boxed flag は既存 transition store cache
  が使っている機構を流用できる。
- **mutation during callback**: src 要素は毎 iter fresh read
  なので値の書き換えは仕様通り反映。result array は
  callback から到達不能 (引数に渡らない) ので変異なし。
  map の result は length 分確保済み、store 先 index は
  callback 結果確定後で miss しない。
- **thisArg**: InlinePlan の This loc は receiver slot 参照。
  fusion では thisArg slot を指す。sloppy mode の this boxing
  (primitive -> wrapper、undefined -> global) は plan 側で
  再現できない。BytecodeFunction に arrow flag はなく
  is_strict のみ (`function.rs:537`)。制限: thisArg が
  object か、callback が strict の場合のみ fusion。arrow は
  this を読まない限り (plan に This loc が現れない限り) 無条件
  可。plan 解析で This 使用有無を記録すれば判定できる。
- **species**: prepare で既定判定に失敗したら miss。
  判定関数は private (blocker B1)。代替: proto ==
  realm ArrayPrototype かつ own constructor なし、までを
  JIT側で再現し、Array.prototype.constructor と
  Array[Symbol.species] の既定性は…ここが再現しきれない。
  選択肢は (a) has_default_array_species_create の pub 化を
  「original 変更」として許容するかユーザー判断、(b) guard
  repatching 的に「species が既定だった」ことを fill 時に
  検証し、Array.prototype / Array constructor への validity
  guard で無効化を検出する。guard 取得 API が JIT側から
  使えるか要確認。(b) が境界内だが部品が多い。
- **exceptions**: inline callback 本体は throw しない subset
  (TDZ check は miss -> resume helper がその iter から
  call_object で再実行し、例外はそこで発生する。TDZ が
  callback 内で捕捉される形は plan が弾く: exception handler
  ありは analyze_inline が除外済み)。prepare の allocation
  失敗・GC は helper 内で処理。resume helper の例外は通常の
  effectful helper と同じ Throw exit。
- **GC**: 状態は frame slot の Value (result/src/accumulator/
  callback) として root 化。生成ループ内では allocation なし
  (callback plan が割当なし subset の間)。budget safepoint
  helper を挟む場合は slot 状態が最新であること。dense ptr
  等の raw pointer は register に保持せず毎 iter slot の
  Value から再導出する (GC で移動しうる前提)。
- **reentrancy**: callback が同じ site の map を再帰実行しても
  状態は frame slot ごと別なので問題なし。plan は不変。
  callback が caller の argv slot を書き換える経路はない
  (scope store 経由で caller local を変える場合は、状態 slot
  に argv を流用していると衝突しうる。状態 slot は dest +
  argv のうち「callback の scope から到達不能」なものに限る
  か、spill stack 側に置く。spill は helper call をまたいで
  生きないので、resume helper へ渡す状態は frame slot 必須。
  dest slot は call 結果の置き場で scope からは通常到達不能
  だが、dest が scope に捕捉された local と同一 slot の場合
  はありうる。prepare 時に dest/argv slot の使用可否を
  caller bytecode から判定するより、状態専用に「argv の
  後ろ」… frame layout 上の空きはない。現実解: 状態は
  dest + argv[0..] を使い、callback plan に scope store が
  ある場合は fusion を諦めるか、scope store 先が caller
  frame の slot と alias しないことを…判定不能。よって
  **scope store を含む callback は v1 除外**が安全。closureLoop
  型の counter 更新 callback は対象外になるが、map/filter/
  reduce の典型 callback は純粋か scope load のみ。)
- **polymorphic callback site**: plan は1 site 1 callback
  identity。別 callback が来たら guard miss -> generic。
  arrayPipeline の各 site は単相。callbackPipeline (0.88x) は
  builtin 経由でない通常 call なので fusion 対象外 (segment
  entry コストの問題で別件)。

### 2.3 sort の扱い
sort は descriptor に収まらない (ループでなく再帰 merge、
gather/writeback、comparator 引数形、undefined/hole 政策)。
汎用骨格への組み込みは「comparator stub」方式が別途必要:
- comparator InlinePlan を単独の native stub として compile し
  (win64、引数2 Value、戻り Ordering or miss)、JIT側
  (jit_bridge.rs) に merge sort driver を複製して stub を
  直接呼ぶ。miss (SMI でない、this-prop が2つ等) したら
  その比較だけ call_object。
- 現 comparator `(x,y)=>x.v-y.v||x.i-y.i` は arg-prop get が
  2種 x 2引数 + 条件分岐 + double 可能性。現 InlinePlan は
  this-prop 単一のみなので、arg-prop get (shape guard 付き)
  の拡張が前提。sortObjects の要素は同一 shape の object。
- gather/writeback は dense 前提で直接コピー。undefined は
  末尾、hole は除外して末尾 delete 相当 (len 調整)。
  comparator の副作用で配列が変異しても、gather 済み Vec に
  対して sort する現行意味論をそのまま複製すれば一致。
- 効果見積もり: sortObjects 1323ms、comparator 呼び出しは
  2000 sort x (300 log 300 ~ 2500比較) = 5M回。1回 ~200ns
  超が境界+prop get。stub 化で 1回 ~20-30ns なら
  400-600ms 級の削減が見込めるが、merge sort の Vec 確保
  (再帰ごとに確保) も残る。driver 複製時に scratch buffer
  1本の merge sort にすればそこも削れる (比較列が現行と
  同じになるよう merge 手順を合わせる)。

## 3. 代替案の比較

| 案 | 内容 | 長所 | 短所 |
|---|---|---|---|
| 1. メソッド別 full fusion | map/filter/... を個別に生成コード化 | 各々最適 | 意味論表面がメソッド数倍、保守不能。却下 |
| 2. 汎用 driver + descriptor + callback plan 展開 (推奨) | 上記 2.1 | 骨格1つ、descriptor 追加で拡張、resume helper が意味論の受け皿 | prepare/resume helper と状態 slot 設計が要る。double/Rem plan 拡張が前提 |
| 3. builtin helper 内から callback segment 直接呼び | Rust driver ループはそのまま、call_object の代わりに JIT segment を直接実行 (lazy frame 変形) | 生成コードのループが不要、意味論は Rust 側に残る | frame push 相当 (引数配置、admission、finish) が残り、利得は境界の一部のみ。callback が leaf でない場合にも効く汎用性はあるが、arrayMap の主コスト (has/get/key 生成 + call 往復) のうち has/get/key は残る |
| 4. map/filter chain 認識 | `.filter().map().filter()` を1ループに融合 | 中間配列が消える | site をまたぐ解析、意味論 (中間配列の観測可能性) が重い。案2の後段候補 |

案3は「callback stub」として sort では推奨形になる (driver が
再帰 merge のため生成コード化が割に合わない)。つまり最終形は
**案2 (線形メソッド群) + 案3変形 (sort comparator stub)** の
併用で、callback plan 解析・guard・miss の部品は共通。

## 4. 段階実装計画

- **Phase 0 (前提)**: InlinePlan 演算拡張。double 対応 Bin/BinImm
  (emit_numeric_inline の spill 版、正規化遅延と整合)、Rem/RemImm
  (SMI + double)、arg-prop get は Phase 3 まで不要。
  単体でも A+B+C の適用範囲が広がる (double leaf callee)。
  計測: arrayMap callback が plan 化できること、既存 bench
  無回帰。
- **Phase 1 (最小 slice)**: map のみ。descriptor 1件、
  prepare/resume helper、生成 driver、FusionSite 記録。
  制限: dense src、既定 species (blocker B1 の解決が前提)、
  callback は scope store なし・this 使用なし or thisArg
  object/strict、argc 1-2。計測: arrayMap 262 -> 目標
  60-100ms。resume 経路の正確性テストをここで固める。
- **Phase 2**: descriptor 追加で filter / forEach / reduce /
  some / every / find / findIndex。driver 共通化の検証。
  計測: arrayPipeline 533 -> 目標 300-380ms、jsonTransform。
- **Phase 3**: sort comparator stub + JIT側 merge driver。
  arg-prop get plan 拡張込み。計測: sortObjects 1323 ->
  目標 700-900ms。
- **Phase 4 (任意)**: chain 認識、reduceRight、findLast 系、
  callbackPipeline 型の通常 call 側の手当ては別件。

見積もり根拠: arrayMap は callback 1M回で 262ms =
262ns/要素。生成ループ + inline callback なら要素あたり
20-40ns + result 確保 (2000回) で 40-80ms 級。arrayPipeline は
callback 約1.8M回 (filter200+map67+filter67+reduce33 を
5000回) で 533ms、fusion で 200ms 前後の削減見込み。
sort は上記 2.3。いずれも VM ノイズ下の概算で、Phase 1 の
実測で較正すること。

## 5. リスク / blocker

- **B1 species 既定判定が private**: `has_default_array_
  species_create` (`array_object.rs:299`) は private fn。
  選択肢: (a) pub 化 (original ファイル1行変更、境界の例外
  として要ユーザー判断)、(b) JIT側で再現 + validity guard。
  (b) は Array.prototype.constructor の既定性と
  Array[Symbol.species] getter の既定性を guard する部品が
  要り、guard API の可視性確認から必要。Phase 1 の着手前に
  決めること。map/filter 以外 (forEach/reduce/some/every/
  find) は species 不要なので、**Phase 1 を forEach/reduce
  から始める**回避策もあるが、計測対象 arrayMap が
  species 必須なのが悩ましい。
- **B2 状態 slot の alias**: 2.2 reentrancy 参照。scope store
  callback 除外で回避。dest slot 流用も同じ理由で、callback
  が scope 経由で dest local を書く場合に壊れる。scope store
  除外が同時にこれも守る (書く手段が scope store のみのため。
  this-prop store は receiver 経由で、receiver が caller の
  状態 slot を指す object の場合… thisArg が src/result と
  同一でも状態 slot 自体は frame 内なので到達不能)。
- **B3 budget / safepoint**: 長大配列で生成ループが budget を
  食い切る。resume helper 引き継ぎなら正しさは保てるが利得が
  頭打ち。safepoint helper で budget refill する形が本命だが、
  GC 時に状態 slot が root であること、code cache 無効化
  (GC で plan/code clear) と実行中 segment の整合を確認する
  必要がある。既存 budget exit の扱い (segment 終了 ->
  interpreter) とは違う経路になる。
- **B4 proto indexed property**: 2.2 hole 参照。純粋 callback
  では prepare 時検証で足りるが、scope load 経由で
  Array.prototype を変異させる callback は「純粋」でも
  到達可能 (global 経由)。厳密には validity guard 毎 iter
  チェック (boxed flag 1 load + compare) が安全で、コストは
  小さい。最初から入れるのがよい。
- **B5 plan 拡張の正規化整合**: double Bin の結果を result
  array へ直接 store する場合、非正規 double (整数値) を
  heap へ書いてはいけない (escape 点)。store 前に正規化
  するか、emit_numeric_inline の正規化付き store を使う。
  accumulator は slot 内なので遅延可、ただし resume helper
  へ渡す前に canonicalize。
- **B6 code size / compile time**: driver + callback 展開で
  call site ごとに数百バイト。site 上限 128、plan 入り body
  は persistent cache bypass (既存方針踏襲)。

## 6. テストマトリクス

- 正確性 micro (interp vs jit checksum + 個別 assert):
  hole あり配列、proto indexed property、length 変更
  (push/shrink during callback)、要素書き換え、thisArg
  (object/primitive/undefined x strict/sloppy/arrow)、
  species 改変 (constructor 差し替え、@@species、subclass)、
  callback 例外 (途中 iter)、callback が別 callback へ差し替え
  (多相 site)、src が sparse 化、frozen/sealed src、
  array-like (非 Array receiver)、reduce 初期値なし/空配列、
  find の hole visit、sort: undefined/hole 混在、NaN 返す
  comparator、comparator 例外、安定性 (同値要素の順序)。
- GC stress: fusion ループ中の allocation (result 確保、
  resume 経路)、budget 切れ resume。
- 回帰: bench TOTAL / realworld TOTAL、propRead/propWrite
  無回帰、tests 95/95 + 22/22 維持 + 新規 fusion テスト。
- stats モードでは fusion 無効 (既存 inline と同方針)。

## 7. 推奨と判断点

推奨: 案2 + sort stub の併用、Phase 0 -> 1 -> 2 -> 3。
判断点は3つ:
1. **B1 species**: pub 化を境界例外として認めるか、JIT側
   再現 + guard で行くか、Phase 1 を species 不要メソッド
   から始めるか。
2. **scope store callback 除外**を受け入れるか (counter 更新
   型 callback は対象外。緩めるなら状態 slot の置き場の
   再設計が要る)。
3. **budget refill safepoint** を Phase 1 から入れるか、
   まず resume 引き継ぎ (長大配列で利得頭打ち) で測ってから
   判断するか。arrayMap の 500要素 x 2000回なら resume
   引き継ぎでも budget 内に収まる見込みで、Phase 1 は
   後者で十分。

## Status 2026-12-20: Phase 0+1 implemented locally (not pushed)
Phase 0 commit 8a78bd52; Phase 1 map fusion implemented as designed with
deviations: state in driver stack slots (not frame slots, avoids dest
aliasing), species rechecked in prepare per entry (no cached validity
guard needed), hole -> resume (covers proto indexed mutation), budget
charge = max(plan instrs, 4) per iter, resume on exhaustion.
arrayMap 262 -> 113ms; arrayPipeline 533 -> 453ms. Phase 2 descriptor
additions (filter/forEach/reduce/some/every/find) and budget refill
safepoint are next; sort stub Phase 3 unchanged.

## Status 2026-12-20: Phase 2 implemented locally (not pushed)
filter/forEach/reduce/reduceRight/some/every/find/findIndex
descriptors on the Phase 1 skeleton, as designed. Deviations:
reduce no-initial fuses only when the first visited element is
present (otherwise prepare miss -> generic TypeError/hole search);
truthiness via fast bool check + jit_truthiness helper. InlinePlan
StrictEqual added; plan Rem EDX-clobber bug fixed (budget register).
arrayPipeline ratio 1.29x -> 2.15x (jit median 312 vs interp 672,
VM slow period); per-method micros ~2.1x; bench arrayMap no
regression. Tests 97/97 + 22/22. Next: budget refill safepoint,
then Phase 3 sort comparator stub (needs arg-prop plan extension).

## Status 2026-12-20: budget refill safepoint implemented locally (not pushed)
Driver loop head refills via jit_fusion_refill when EDX < charge+16
(plan guard needs edx>=16; without the +16 the plan missed to resume
before refill could fire). Refill accounts exactly by growing
segment.budget, polls safepoint when required (grant capped
interval-1), GC-stress collects with rooted stack state and falls
back to resume, termination exits with Terminated kind. Large-array
micros parity -> ~2.6x at 5k; bench arrayMap ~106 -> 13ms,
realworld arrayPipeline 312 -> 61ms (repeated small calls no longer
drain segment budget into resume). map100k still parity
(allocation/GC dominated). Tests 98/98 + 22/22. Next: Phase 3 sort
comparator stub.

## Phase 3 sort comparator stub (2026-12-20, local commit, not pushed)

Shape chosen: Rust merge driver in jit_bridge (`jit_fusion_sort`)
+ generated comparator stub, invoked from the generated call site
via helper. Sort algorithm semantics stay in Rust, reproducing
the builtin's split (len/2), stable merge (left unless Greater),
undefined-last without comparator, NaN result = Equal, ToNumber
coercion of non-number results, gather-then-writeback (exception
mid-sort leaves array unwritten), tail deletion for holes.
Receiver must be fast dense array and comparator closure must
match the recorded plan, else miss to generic builtin before any
side effect (array-like coercion, frozen, default sort,
non-function comparator TypeError all generic). Writeback is
direct dense only if still fast dense with snapshot length,
else generic set/delete (mutation during comparator).
Stub miss patches arg-prop shape guards from operands and
retries once; still miss -> call_object for that comparison.
GC/epoch change disables stub for the remainder.

Prerequisites landed with it:
- InlinePlan GetArgProp: GetNamedProperty on an argument with
  per-name patched shape/disp guard (own inline data property
  only; getter/proto/accessor/external never hit). Also used by
  ordinary inlining, patched from argv on miss.
- JumpCond general truthiness + JumpToBooleanTrue/False
  acceptance in analyze_inline (the `x.v-y.v || x.i-y.i` shape
  compiles to JumpToBooleanTrue; bool-only JumpCond rejected
  the plan). Pointers miss.
- Bitwise double operands: Route::Bitwise manual path converts
  double via ToInt32 (cvttsd2si low32, |x|<2^63, NaN->0) when
  operands not proven SMI. Without this the LCG seed loop
  guard-exited every iteration, the sort call site was almost
  never reached in a native segment, and fusion never recorded
  in the realworld shape (sortObjects stayed parity despite the
  stub working in pure-sort micros).

Numbers (2026-12-20, interleaved medians, VM slow period):
- sortObjects micro: interp 1465 -> jit 431ms (3.4x)
- realworld sortObjects: interp 1421 -> jit 398ms (3.57x);
  realworld TOTAL 6196 -> 5480 (1.13x, other kernels noisy)
- pure sort numeric (2000x2000 slice+sort): 8559 -> 2426 (3.5x)
- pure sort objects (5000x300 slice+sort): 2516 -> 866 (2.9x)
- bench TOTAL jit 710 vs interp 2702 (slow period absolutes)
- correctness micro sort_correct.js ok interp/jit/GC-stress;
  tests 99/99 JIT integration + 22/22 core unit; Windows msvc
  type-check passes (link/runtime still unverified).
