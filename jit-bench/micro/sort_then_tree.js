// Cross-kernel handle-accumulation repro: sortObjects-shaped work
// first, then treeTraversal-shaped allocation work, same process,
// repeated. If sort/fusion helpers leak handles into the dispatch
// scope, later tree runs slow down (GC scans/retains them).
function sortObjects(n) {
  let out = 0;
  for (let k = 0; k < n; k++) {
    const a = [];
    let seed = 1234567 + k;
    for (let i = 0; i < 300; i++) {
      seed = (seed * 1103515245 + 12345) & 0x7fffffff;
      a.push({ v: seed % 10000, i });
    }
    a.sort((x, y) => x.v - y.v || x.i - y.i);
    out += a[0].v + a[150].v + a[299].v;
  }
  return out;
}
function treeTraversal(n) {
  function build(depth, v) {
    if (depth === 0) return { v, left: null, right: null };
    return { v, left: build(depth - 1, v * 2 + 1), right: build(depth - 1, v * 2 + 2) };
  }
  function sum(node) {
    if (node === null) return 0;
    return node.v + sum(node.left) + sum(node.right);
  }
  let out = 0;
  for (let k = 0; k < n; k++) {
    const root = build(10, k % 7);
    out += sum(root) % 100000;
    const stack = [root];
    let seen = 0;
    while (stack.length > 0) {
      const node = stack.pop();
      seen += node.v & 7;
      if (node.left !== null) stack.push(node.left);
      if (node.right !== null) stack.push(node.right);
    }
    out += seen % 1000;
  }
  return out;
}
for (let round = 0; round < 3; round++) {
  let t = Date.now();
  const s = sortObjects(2000);
  const sortMs = Date.now() - t;
  t = Date.now();
  const tr = treeTraversal(300);
  const treeMs = Date.now() - t;
  console.log("round", round, "sort", sortMs, s, "tree", treeMs, tr);
}
