// N prototype-read sites in one loop. Sites that share an 8-way IC group
// must coexist; see TECHNIQUE_SURVEY.md section 1.1.
function run(sites, iterations) {
  let proto = '', body = [];
  for (let i = 0; i < sites; i++) {
    proto += `C.prototype.m${i}=${i % 7};`;
    body.push(`o.m${i}`);
  }
  const kernel = new Function(`function C(){} ${proto}
    var o = new C();
    return function(n){var s=0;for(var i=0;i<n;i++){s=(s+${body.join('+')})|0}return s}`)();
  let best = Infinity, result;
  for (let round = 0; round < 5; round++) {
    const start = Date.now();
    result = kernel(iterations);
    best = Math.min(best, Date.now() - start);
  }
  console.log(`sites=${sites} ${best}ms ${result}`);
}
for (const sites of [4, 16, 32, 64, 96]) run(sites, Math.floor(6400000 / sites));
