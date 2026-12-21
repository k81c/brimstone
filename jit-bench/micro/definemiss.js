function C(v){ this.x=v; this.y=v+1; }
let t=0; for(let k=0;k<200;k++){const c=new C(k); t+=c.x+c.y;} console.log(t);
