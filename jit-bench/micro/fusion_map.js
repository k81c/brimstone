const a=[]; for(let i=0;i<500;i++)a.push(i*1.5);
let s=0; for(let r=0;r<2000;r++){const b=a.map(x=>x*2+1); s+=b[499];}
console.log(s);
const holes=[1,,3]; console.log(holes.map(x=>x*2).length, 1 in holes.map(x=>x*2));
console.log([1,2,3].map(function(x){return x+this.v;},{v:10}).join(","));
class MyArr extends Array {}
console.log(new MyArr(1,2).map(x=>x+1) instanceof MyArr);
