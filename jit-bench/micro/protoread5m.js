function C(){this.a=1;}C.prototype.x=7;const o=new C();let s=0;for(let i=0;i<5000000;i++)s+=o.x;console.log(s);
