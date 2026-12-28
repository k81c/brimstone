# 他エンジンの分析: 適用外と判断したもの (2026-12-28)

`TECHNIQUE_SURVEY.md` の付属文書。調べた JavaScript エンジンのうち、**そのままでは Brimstone に適用できないもの**と、その理由をまとめる。
適用候補として残した手法は、サーベイ側(2.2 節、4.2 節)に置く。

- 各リポジトリを浅く clone し、設計文書と関係するソースを読んだ。**ビルドも実行もしていない。**
- 性能の数値はすべて各プロジェクトの自己申告〔文献〕。計測機もベンチも異なるため、エンジン間の比較には使えない。
- 「適用外」は Brimstone の制約(下記)に対する判断で、エンジンの優劣ではない。

判断の基準:

| 記号 | 適用外の理由 |
|---|---|
| **言語** | 実装言語(Go、.NET)の制約を避けるための技法で、Rust + 機械語生成には前提がない |
| **方針** | SSA、deopt、多段最適化。両ブランチで方針として除外している |
| **表現** | 値、オブジェクト、GC の方式が違い、移すと VM の作り直しになる |
| **interp** | インタプリタだけの改善。jit/perf は対象外で、jit/integrated なら検討の余地がある |
| **未実装** | 該当する機能が設計だけで、実物がない |

## 0. 一覧

| エンジン | 確認した版 | 言語 / ライセンス | 実行方式 | jit/perf | jit/integrated | 残した候補(サーベイの番号) |
|---|---|---|---|---|---|---|
| cloison | f09b77e | Rust nightly / Apache-2.0 | tail-call interp + stencil JIT | 本体は適用外(表現) | 一部参考 | 2.2-8、13、14 / 4.2-4、7、10、11 |
| go-quickjs | 6bca812 (v0.50.0 以降) | Go + 生成 asm / MIT | interp + baseline + SSA | 上位 tier は適用外(方針) | 同左 | 2.2-7 / 4.2-4 の判断材料 |
| j8 | 60d5cf8 | Rust nightly / BSD-3 | interp + SSA JIT | 適用外(方針) | 適用外(方針) | 2.2-14 の参考 |
| sanderling | 81daf91 | Rust / エンジンは BSD-3 | j8 の派生 | 適用外(方針) | 適用外(方針) | なし |
| coggg-js | 9e3ce11 | Rust / MIT・Apache-2.0 | interp + 推測 JIT | 適用外(方針、表現) | 適用外(表現) | 2.2-7、8 の参考 |
| ecmar | a97e6a3、0ccc899 | Rust / Apache-2.0 | interp + baseline + Cranelift | 適用外(方針) | 適用外(方針) | なし |
| Starling | c7ca1b4 | C# / Apache-2.0 | interp + .NET IL へのループ JIT | 適用外(言語) | 適用外(言語) | 2.2-14 の参考 |
| katsu | fe21fec | Rust / MIT・Apache-2.0 | interp のみ | 適用外(未実装) | 一部参考 | 4.2-4 の問い、4.2-10 の参考 |
| quickjs-rust | c29d5ef | Rust / MIT | レジスタ interp | 適用外(interp) | 一部参考 | なし(計測手法のみ) |
| ekuma | 8eee119 | Go / 0BSD | 3 段 interp | 適用外(言語、interp) | 適用外(言語) | なし |
| jswani-go | baf6ec2 | Go / MIT | スタック interp | 適用外(言語、interp) | 適用外(言語) | なし |
| okojo | f417329 | C# / MIT | レジスタ interp | 適用外(言語、interp) | 適用外(言語) | なし |
| spacey | 9d7300a | Rust / MPL-2.0 | interp のみ | 適用外(未実装) | 適用外(未実装) | なし |

全体としては、次の 3 点が言える。

1. **速いエンジンは、SSA + deopt か、値の型ごとの版分けのどちらかを使う。** Brimstone の方針で採れるのは後者だけで、
   その実例が cloison(中間表現はバイトコードのみ、SSA なし)。
2. **JIT のないエンジンの工夫の多くは、dispatch の回数と費用を減らすもの。** 機械語を出す JIT では dispatch が消えるため、移す対象がない。
3. **copy-and-patch の評価は割れている。** 採用して成功した例(cloison)と、作ってから置き換えた例(go-quickjs)がある(2.3 節)。

## 1. JIT を持つエンジン

### 1.1 cloison

<https://github.com/cesar-kunz/cloison>

**構成**: `become` を使う tail-call interpreter と、Rust で書いた stencil を LLVM でビルド時にコンパイルする copy-and-patch JIT。
SSA はなく、バイトコードが唯一の中間表現。前向きの型推論(I32 ⊂ F64 ⊂ Any)で、生きている値の型ごとに領域の版を作る。

**数値**〔文献〕: Octane は JIT なし 7,697、JIT あり 30,205(同じ表の V8 は 77,018)。

**本体が適用外な理由**

- nightly の `become` と、stencil 用のビルド工程が前提。本リポジトリは stable 1.100.1 固定。
- NaN-box、型付きフィールドを持つ shape、独自の heap が最適化の土台になっている。Brimstone へ移すと VM の作り直しになる。
- 大きなプログラムでの再コンパイルの多さを、プロジェクト自身が弱点に挙げている。

**残した候補**: 今回調べた中で方針が最も近い。次の項目をサーベイに載せた。

| 手法 | cloison の計測〔文献〕 | サーベイ |
|---|---|---|
| 関数サイズで版数の上限を変える(400 命令未満 4、1,600 未満 2、それ以上 1) | — | 2.2-8 |
| 合流をまたぐフィールド読み取りの再利用、guard のループ外移動 | — | 2.2-13、14(実プログラムで計測し、見送り) |
| 直接呼び出しで caller が callee の frame を書く | 入口 wrapper の除去で相互再帰 −18%、DeltaBlue −4.8% | chain call で類似の構造を実装済み |
| 呼び出し先が変わる site 用の表 | gbemu −17% cycles | 多相 plan と重なる |
| GC をまたぐ生値をコンパイルエラーにする型(`Fresh`)と静的解析 | 約 50 件の実バグを発見。費用は micro で 1% 以内、Octane では差なし | 4.2-10 |

**負の結果も参考になる**: closure の検査を省いても約 1% しか変わらず、「クリティカルパス外の命令はほとんど効かない」と結論している。
サーベイ 5 節の「IC の命令を削る最適化は追わない」と同じ向きの証拠になる。

### 1.2 go-quickjs

<https://github.com/go-quickjs/go-quickjs>

**構成**: asm を生成するレジスタ interpreter、template 方式の baseline、SSA の最適化 tier の 3 段。
baseline は関数長の 8 倍、最適化 tier は 400 倍の実行量で入る。

**数値**〔文献〕: V8 suite の時間は C 版 QuickJS の 0.31(interp)、0.16〜0.18(JIT)。

**適用外な理由**: 最適化 tier は SSA、deopt、background compile が前提(方針)。asm interpreter は Go の dispatch の遅さを避けるもの(言語)。

**読み取れたこと**

- **baseline は、stencil 方式を実測したうえで template 方式に置き換えられた。** handler を写した stencil は 1 命令あたり最大 205 バイトになり、
  コンパイル時間の基準も満たせなかった。handler より仕事を減らした template は 83〜124 バイト、0.30〜0.45µs/命令。
- **ピーリングの費用**: 事前の見込みはコンパイル時間 +3〜8%。実際には値の数が 9〜54% 増えた。
  Box2D、NavierStokes などは、コンパイル費用のために初回実行が 12〜22% 遅くなった(ピーリングだけでなく、同じ段階のインライン展開などを含む値)。
- **やめたもの**: nursery、整数用のタグ、tier-up の後ろ倒し、deopt 後の再コンパイル遅延、`instanceof` の共有 cache(−1%)、3〜4 連のプロパティ読み取りの融合など。
- **計測**: コード配置だけで 495ms と 600ms に分かれた例がある。配置を複数変えて測っている。

### 1.3 j8 と sanderling

<https://github.com/0x00-community/j8>、<https://github.com/sanderlingbrowser/sanderling>

**構成**: 固定長 3 番地バイトコードの interpreter から、baseline を挟まずに推測 SSA JIT へ入る。
エスケープ解析、深さ 4 までのインライン展開、再帰の 2 段展開、OSR 入口での 1 回のピーリング、24 回の deopt で打ち切り。
sanderling は Servo ベースのブラウザーで、`js/` にあるエンジンが j8 の派生。crate 構成は同じで、差分は一部のファイルにある。
別エンジンとしての分析は不要と判断した。

**数値**〔文献〕: V8 比の時間は、同じリポジトリの文書間で 1.7 倍(`performance.md`)と 1.1 倍(sanderling 側の README)に分かれている。
版が違うためと思われるが、確認していない。array、sort、string、json、regexp では V8 の jitless より遅い、と自ら書いている(1.9〜4.2 倍)。

**適用外な理由**: JIT の利得が SSA、frame state、deopt に依存している(方針)。nightly 必須。

**読み取れたこと**: 計算ループでは V8 並みでも、組み込みが支配的な処理では JIT が効かない。Brimstone で組み込みの fast path と RegExp JIT を先に進めた順序と合う。

### 1.4 coggg-js

<https://github.com/theraghavraman/coggg-js>

**構成**: 依存なしの Rust エンジン。16 バイトの enum 値、配列番号によるオブジェクト参照、mark-sweep + 新旧世代。
JIT は「interpreter の後継ではなく同等のもの」と位置づけ、レジスタも frame も interpreter と同じ場所に置く。

**数値**〔文献〕: Octane の幾何平均で V8 12.4 より 5.1 倍遅い(0.5 版)。小さい関数のインライン展開で、0.4 版の 7.3 倍から改善した。

**適用外な理由**

- 推測が外れると interpreter へ抜け、外れた推測を避けて作り直す(方針)。
- 16 バイトの値と番号参照は、Brimstone の 8 バイト Value と直接ポインターに合わない(表現)。

**読み取れたこと**: frame を共有し、任意の命令で interpreter に戻れる設計は、Brimstone の現在の JIT と同じ(サーベイ 4.1 の L0)。
その構造のまま、ループ先頭の型事実を不動点まで求め、数値をレジスタに置いている。
**SSA なしでも合流をまたぐ事実を持てる**実例で、2.2-7、8 の参考になる。
「推測は外れてもよいが、事実は間違えてはならない」という区別と、「命令内の最後の離脱点より前では何も変更しない」という規則も、exit 契約の検証にそのまま使える。

### 1.5 ecmar

<https://github.com/ml-rust/ecmar>、<https://github.com/nizammufid/ecmar>

同じプロジェクトの 2 つのリポジトリ。ml-rust 側のコードが 2 倍以上あり、更新も新しいため、そちらを主に見た。

**構成**: NaN-box、移動しない arena の GC、peephole で融合・特化する Tier-1 バイトコード、x86-64 baseline、Cranelift の最適化 tier(background compile)。

**適用外な理由**: 主な利得は Cranelift による最適化 tier(方針)。Tier-1 の融合は dispatch の削減が目的で、機械語では不要。
性能の公表値は見つけられず、効果を判断する材料がない。

**読み取れたこと**: `jit/mod.rs` が、**生成コードが持つ生ポインターごとに「所有者・無効になる条件・再取得の規則」を表にしている**。
Brimstone でも `jit.rs` の冒頭に同じ表を置く価値がある(文書だけの変更)。

### 1.6 Starling

<https://github.com/voltern-org/starling>(同名の .NET 製ブラウザーが別にある。ここではこのリポジトリを指す)

**構成**: C# の interpreter と、back-edge 1,000 回で発動して .NET IL を出すループ JIT。機械語への変換は .NET の JIT に任せる。

**適用外な理由**: レジスタ割り付けと命令選択を .NET に任せる設計で、dynasm の 1 パス生成には移せない(言語)。
`p = p.add(v.scale(k))` のような形に絞った最適化は、特定ベンチへの依存が強い。

**読み取れたこと**: ループ中のオブジェクトのフィールドを局所変数として運び、出口で書き戻す。
2.2-14 の考え方と同じだが、「スクリプトを実行し得る他の操作がないループ」に限っている。この制限が安全性の要になる。

## 2. katsu

<https://github.com/tamnd/katsu>(fe21fec、2026-08-31、0.1.8)

### 2.1 何があり、何がないか

**動くもの**: 構造体の enum を `loop { match }` で回す interpreter、shape、命令ごとの inline cache、4 GiB の cage に置く 32bit 参照。

**設計だけのもの**

- **JIT**: `katsu-jit` は tier と deopt 理由の型定義だけ(61 行)。`katsu-stencils` の stencil 表は空。
- **opcode の DSL**: 意味定義を 1 本にする設計だが、現在の interpreter は手書きの `match`(8,474 行)。
- **GC**: collector はまだない。

test262 は 12.31%。`fib` は Node の約 16 倍の時間がかかる〔文献〕。
main 以外のブランチは依存更新の自動 PR だけで、JIT の実験は残っていなかった。
README が挙げる `katsu-bench`、`katsu-compat`、`bento` は確認していない。

**適用外な理由**: 移せる JIT の実装がない(未実装)。値の圧縮と cage は VM 全体の作り直しになる(表現)。

### 2.2 interpreter で実測された 3 つの罠

文字列対応を足しただけで、無関係な加算ループが 167% 遅くなった。原因はどれも測った命令の外にあった〔文献〕。

| 原因 | 対処 | Brimstone での扱い |
|---|---|---|
| 遅い経路の変換が dispatch の `match` に inline 展開され、レジスタを奪う | 数値の判定だけを inline にし、残りを `#[cold] #[inline(never)]` に出す | jit/integrated で handler を触るときの確認項目 |
| `#[inline(never)]` だけで `#[cold]` がなく、ループの値が退避される(Windows でのみ 32% 悪化) | `#[cold]` を付ける | 同上。**Linux の計測だけでは見つからない** |
| interpreter の構造体が 72 → 344 バイトに増える | `Box` に出す | `VM` にフィールドを足すときの注意点 |

ほかに frame header を 24 → 40 バイトにしたら呼び出しが 14% 遅くなった例、`new` の処理を dispatch ループ内に書いたら
`new` を使わない呼び出しが 5〜8% 遅くなった例がある。
いずれも「interpreter の改変は、触っていない命令の速度も変える」ことを示し、jit/perf で interpreter を変えない方針を支持する。

### 2.3 katsu の「未解決の問い」に、今回の調査で言えること

katsu は最大の技術的リスクとして「copy-and-patch は、多相な JavaScript の操作でも競争力のあるコードを出せるか」を挙げ、
公表された結果がないとしている(2026-08 時点)。その後の 2 例で、部分的に答えられる。

| | cloison | go-quickjs |
|---|---|---|
| stencil の作り方 | JIT 専用に Rust で書き、型とレジスタの組ごとに版を持つ | interpreter の handler を写す |
| 結果 | JIT で Octane が約 3.9 倍 | 大きく遅いコードになり、template 方式へ置き換え |
| 必要だったもの | 型推論、版の管理、レジスタの割り当て(3,969 個の stencil を 1,656 項目に圧縮) | handler より仕事を減らすこと |

**「stencil か手書きか」より、「handler の複写か、型に応じて仕事を減らしたコードか」の差が大きい**と読める〔推定〕。
Brimstone の手書き template JIT は、すでに後者にあたる。このため copy-and-patch への置き換えは、引き続き見送りとする(サーベイ 5 節)。
意味定義を 1 本にする目的で使う場合(4.2-4)も、handler をそのまま写す形では遅くなる見込みが強い。

## 3. JIT を持たないエンジン

### 3.1 quickjs-rust

<https://github.com/lewin671/quickjs-rust>

**構成**: 12 バイト命令のレジスタ VM 1 本。以前あった特定ループ・末端関数専用の高速 tier 群(8 種)を撤去し、単一の VM に統合した。

**適用外な理由**: 命令融合、frame の共有、専用 opcode はすべて interpreter 側の改善(interp)。

**読み取れたこと**

- **専用の高速経路を積み重ねた設計は、撤去された。** Brimstone の JIT にも専用 helper と fusion が多い。
  2.1 節の移植では、専用経路を増やすより plan などの汎用の仕組みに寄せるほうがよい。
- 変更ごとに対象、対照、閾値、試行回数を先に固定し、外れたら捨てる運用をしている。記録された案の多くは却下されている。
- 計測の知見として、小さなループは配置だけで 10% 以上動く。命令数の変化は配置では説明できない。
  確保回数の多さは費用の大きさを意味しない(確保を 14.8% 減らしても効果は 0.56% 以下)。

### 3.2 ekuma

<https://github.com/hajimehoshi/ekuma>

**構成**: 純 Go。呼び出しも確保もしない fast、JS に再入しない quiet、一般の 3 段の interpreter。

**適用外な理由**: 段を分ける目的は、Go コンパイラーが dispatch ループで起こすレジスタ退避を避けること(言語)。Brimstone の JIT は、helper を cold 側に出すことで同じ分離を達成している。

**読み取れたこと**: 「JS に再入しない」操作を、package の依存関係で機械的に保証している。4.2-1 の副作用メタデータと同じ狙い。
同じ script を 4 つの実行モードで比べ、値だけでなく**エラー文と行・列まで照合する**テストも参考になる(4.2-11)。

### 3.3 jswani-go

<https://github.com/kujirahand/jswani-go>

**構成**: sobek(goja 系)から派生したスタック VM。

**適用外な理由**: Go の interface 呼び出しによる dispatch(約 4ns/命令)を減らす命令融合が中心(言語、interp)。
自らの分析でも、実行命令の約 56% が load/store で、レジスタ形式への移行が最大の改善と結論している。Brimstone はすでにレジスタ形式。

**読み取れたこと**: 数値だけの末端関数のインライン展開で SpectralNorm −41.6%。Brimstone は inline plan で対応済み。
グローバル読み取りの cache は、対象の micro で −57% でも suite 全体では −0.77%。micro の利得が全体に出ない例になる。

### 3.4 okojo

<https://github.com/akeit0/okojo>

**構成**: .NET 10 の managed なレジスタ interpreter。低確保と NativeAOT 対応を重視する。

**適用外な理由**: 知見の大半が RyuJIT のコード生成に関するもの(言語)。`switch` の分割、ローカル変数の数、`SkipLocalsInit` など。

**読み取れたこと**: 単独では効いた 2 つの変更が、合わせると一部のベンチを 4% 以上悪化させた。改変は 1 つずつ測り、積んだ状態でも測り直す必要がある。
関数ポインターによる dispatch はループで約 2〜3 倍遅く、「dispatch を分ければ速い」が常に成り立つわけではない。

### 3.5 spacey

<https://github.com/quinnjr/spacey>

**構成**: Servo への採用を目標とする初期段階の interpreter。JIT は TODO の項目で、実装はない(未実装)。
参考にできる計測や設計上の結論も、現時点ではない。

## 4. 横断的に使えること

適用外のエンジンからも、手法ではなく**進め方**として次が得られた。

1. **計測**: 配置を変えた複数回の計測と、命令数の併用(go-quickjs、quickjs-rust)。
   サーベイ 1.1 節の「A/B の差が機械の変動と区別できない」問題への対処になる。
2. **生ポインターの台帳**: 無効になる条件と再取得の規則を表にする(ecmar)。
3. **実行モード間の差分テスト**: エラー文と位置まで照合する(ekuma)。
4. **専用経路は増やしすぎない**: 積み重ねた末に撤去した例がある(quickjs-rust)。

## 5. この分析の限界

- 文書を中心に読んだ。ソースの確認は、JIT の有無、構成、文書の裏付けに必要な範囲に限る。
- 開発が速いものが多く、結論は「確認した版」の時点のもの。
- katsu 以外は、main 以外のブランチと Issue を網羅していない。
