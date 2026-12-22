// Same property at one or four syntactic read sites, with 1/2/4/5 shapes.
// Shape selection and loop overhead are included in the reported time.
// Separate bytecode and property caches for each case. Keep construction
// and warmup outside the timed region.
function makeCase(sites) {
    const expression = Array(sites).fill("o.value").join(" + ");
    return new Function("objects", "count", "n", `
        let sum = 0;
        for (let i = 0; i < n; i++) {
            const o = objects[i % count];
            sum += ${expression};
        }
        return sum;
    `);
}

const objects = [
    { value: 1 },
    { a: 0, value: 2 },
    { b: 0, value: 3 },
    { c: 0, value: 4 },
    { d: 0, value: 5 },
];
const iterations = 1000000;
for (const count of [1, 2, 4, 5]) {
    for (const sites of [1, 4]) {
        const read = makeCase(sites);
        read(objects, count, 10000);
        const start = Date.now();
        const sum = read(objects, count, iterations);
        const elapsed = Date.now() - start;
        let expected = 0;
        for (let i = 0; i < count; i++) {
            expected += (i + 1) * Math.floor((iterations + count - 1 - i) / count) * sites;
        }
        if (sum !== expected) throw Error('checksum mismatch');
        console.log('shapes=' + count + ' sites=' + sites + ' checksum=' + sum + ' ms=' + elapsed);
    }
}
