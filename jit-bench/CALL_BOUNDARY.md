# Call境界コスト低減: originalファイル変更を増やさない手法の推論 (2026-12-19)

制約: original側ファイル (vm.rs 等 upstream 由来) への変更を増やさない。
JIT側ファイル (jit.rs / jit_bridge.rs / jit_state.rs / direct_link.rs) の改変と
別ファイル追加は可。インタプリタ意味論は不変、フックは既存のものだけ使う。

## 現状の境界コスト分解

callLoop 86ms / closureLoop 72ms / methodCall 65ms (interp 74/64/60) と
JIT が負けるのはすべて短い callee の往復。1往復の内訳 (推定):
1. caller segment 終了 (packed result decode, finish_segment)
2. helper 経由の frame push (引数コピー、scope/this 設定、戻り先記録)
3. callee admission 判定 (table lookup / cooldown)
4. callee segment 開始 (budget 設定、entry jump)
5. Ret 処理 + caller 再開 (finish, resume 判定)
continuation-linked IC で 1/5 の一部は削れたが 2 が支配的 (実測済)。

## 候補 (軽い順)

### A. Trivial callee inlining (YJIT 3.4 方式)
空・定数返し・self返し・引数返しの callee を call site で直接 move に置換。
- 実装: call IC fill 時に callee bytecode を検査 (jit_bridge 内で完結)。
  該当すれば guard repatching で call site を「identity guard + move」に flip。
- original変更: なし。guard は closure identity imm64、miss は従来 helper。
- 効果範囲: getter 的メソッド、コールバックの自明ケース。methodCall の一部。
- リスク: 低。this/arguments を使う callee は除外すればよい。

### B. Speculative small-callee inlining (本命)
小さい leaf callee (目安 <=16 instr、Call/Effectful/Scope生成なし、
arguments/this/eval なし) の本体を caller segment 内に展開。
- 実装: 初回 call で IC に callee identity + bytecode を記録し、
  caller を再コンパイル (または shadow flip で別 segment へ) して
  identity guard 付きで本体を埋め込む。引数は caller slot から直接参照
  (slot remap)、戻り値は dest slot へ。guard miss は従来 helper call。
- original変更: なし (再コンパイルは JIT 側の判断、code cache 差し替え)。
- 効果: frame push / admission / finish が丸ごと消える。callLoop・
  closureLoop・methodCall・fib (再帰は1段だけ展開でも効く) 全てに効く。
- リスク: 中。scope 捕捉変数 (closureLoop の counter) は scope slot
  直接参照で対応可だが、捕捉の同一性 guard が要る。例外・GC safepoint は
  leaf 制限 (割当なし) で回避。budget は展開分を caller に合算。
- 先行事例: YJIT の trivial method inline、LuaJIT trace inlining、
  V8 feedback-driven inlining の縮小版。deopt は guard miss = helper で代替
  できるため本格 deopt 機構は不要 (これが軽さの鍵)。

### C. Partial inlining (hot path のみ展開)
callee の先頭基本ブロックだけ展開し、続きが要る場合は frame push して
callee segment へ。B の制限を緩める版。
- 実装コストは B より高い (途中状態の materialize)。B で不足したら検討。

### D. Lazy frame materialization (YJIT lazy frame / CPython 3.11 方式)
frame push を投機的に省略し、必要になった時 (例外・GC・再帰・scope生成)
だけ実 frame を作る。
- 実装: JIT 側 shadow frame buffer (別ファイル) に引数・戻り先だけ置き
  callee segment を直接実行。materialize は helper 内。
- original変更: 原則なし。ただし GC が shadow 内の値を root として
  走査できるかが鍵。既存フックで GC 時に JIT state が clear される
  (invalidate_for_gc) ため、shadow 実行中に GC が起きる経路
  (割当する callee) を除外すれば leaf 限定で成立する可能性。
- 効果: B より広い callee に効くが、admission/finish は残る。
- リスク: 中〜高 (GC・例外・stack trace の整合)。

### E. Frame reuse pool
frame 領域を JIT 側でプールし初期化を最小化。CPython frame freelist 方式。
- ただし frame 構造体自体は original 側の所有物で、push の実体は
  helper から呼ぶ original コード。JIT 側でできるのは引数準備の
  事前整形まで。効果は限定的と推定。

### F. Argument/return register convention
callee segment の入口バリアントとして引数をレジスタで受け、戻り値を
レジスタで返す。caller→callee 直接 jump (continuation link) と組合せ。
- frame push 自体は残るため単独では小さい。B/D の補助。

### G. Builtin callback fusion (arrayMap 対策)
Array.prototype.map 等の identity を guard し、ループを生成コード側で
回して callback segment を直接呼ぶ。
- original変更なし (identity guard + 既存 segment 実行)。
- 効果: arrayMap 261ms (interp 同等) が対象。汎用性は低いが確実。
- リスク: 中 (仕様の細部: length 変化、hole、thisArg)。

### H. Self tail-call jump
末尾再帰を自 segment 先頭への jump + 引数 shuffle に変換。
- fib は末尾でないため bench 効果なし。一般コード向け。

### I. Call hoisting / purity speculation
ループ内 call を投機的に外へ。純粋性証明が重く、却下寄り。

## 推論の結論

1. 本命は B (speculative small-callee inlining)。guard miss = 従来 helper
   という既存の逃げ道があるため、deopt 機構なしで投機が成立する。
   これは「境界を速く渡る」ではなく「境界を消す」方向で、
   frame push 支配という実測と一致する。
2. A は B の部分集合として先に実装でき、機構 (IC fill 時の callee 検査 +
   guard repatching flip) を B と共有できる。
3. D は B で届かない中規模 callee 向けの第二段。GC root 問題の切り分けが前提。
4. G は arrayMap 専用だが独立に進められる。
5. E/F/H/I は単独では小さいか重い。

## 実験順序の提案

1. A+B 共通基盤: call IC に callee identity/bytecode 記録、再コンパイル
   トリガ、identity guard repatching。
2. A (trivial) で機構検証 → B (leaf <=16 instr) へ拡張し callLoop/
   closureLoop/methodCall/fib で計測。
3. G (map fusion) を並行候補に。
4. D は B の結果を見て判断。

## A+B+C 実装結果 (2026-12-19, local commit, 未push)
設計: call helper (jit_call_bytecode) が call site ごとに callee の
BytecodeFunction identity を数え、8回同じなら plan 成熟。code cache を
全体無効化 (plan は保持、上限32回) して caller を再コンパイルし、
function identity guard + 展開本体を埋め込む。guard miss (identity/
receiver shape/SMI/TDZ) は従来 helper へ fallthrough するので deopt 不要。
解析で「miss しうる演算は最初の副作用 (this-prop/scope store) より前」
を保証し、miss 時は call 全体を helper で再実行できる。callee local は
生成コードの spill stack、引数は caller argv slot 直接参照、scope は
実 closure から load、this-prop は単一 own property の shape/disp を
guard repatching で patch。GC で plan と code を両方 clear。
対応範囲: A trivial (this-prop get 等)、B leaf <=24 instr (SMI 演算/
bitwise/relational/forward jump/this-prop get+set/scope load+store/
TDZ)、C partial (副作用なし + 条件分岐で守られた Bail、fib base case)。
未対応: double 演算 (miss で helper)、後方 jump (callee 内ループ)、
複数 this-prop、proto/external prop、arguments/eval/try、arrayMap (G)。
計測 (bench best-of-3, 同日): TOTAL 890 -> 677ms。
callLoop 89->13, methodCall 69->10, closureLoop 74->9, trivial 49->7。
fib 30->30 (partial は相殺で中立)、arrayMap 262->264 (対象外)。
interp TOTAL 1926。tests 91/91 + 22/22。inline_correct.js で
double/overflow/string miss、多相 site、shape 変更、getter、closure
再生成、missing arg、GC 圧を確認。direct-link / persistent cache
併用も確認 (plan 入り body は persistent cache を bypass)。
