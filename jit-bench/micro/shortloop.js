// short loops: OSR threshold 32 backedges vs total work
let t=0; for(let k=0;k<20000;k++){let s=0;for(let i=0;i<40;i++)s+=i*3-(i&7);t+=s;} console.log(t);
