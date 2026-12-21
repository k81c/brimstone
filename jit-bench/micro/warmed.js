function warmed(x) {
    x += 1; x += 2; x += 3; x += 4;
    x += 5; x += 6; x += 7; x += 8;
    if (x > 36) { for (let i = 0; i < 320; i++) x += 3; }
    return x;
}
console.log(warmed(1));
for (let i = 0; i < 128; i++) { if (warmed(0) !== 36) throw Error('wrong'); }
console.log('ok');
