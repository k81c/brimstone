function T(name,f){var b=1e9,r;for(var j=0;j<4;j++){var t=Date.now();r=f(500000);b=Math.min(b,Date.now()-t)}console.log(name+' '+b+' '+r)}
class C{#x=1;#y=2;pub=3;static #n=0;
 static get(n){var c=new C,s=0;for(var i=0;i<n;i++)s+=c.#x;return s}
 static set(n){var c=new C;for(var i=0;i<n;i++)c.#x=i;return c.#x}
 static rmw(n){var c=new C;for(var i=0;i<n;i++)c.#x+=2;return c.#x}
 static has(n){var c=new C,s=0;for(var i=0;i<n;i++)if(#x in c)s++;return s}
 static priv(n){var c=new C,s=0;for(var i=0;i<n;i++)s+=c.#m();return s}
 #m(){return this.#y}
 inc(){return this.#x++} read(){return this.#x}
 static acc(n){var c=new C,s=0;for(var i=0;i<n;i++)s+=c.#g;return s}
 get #g(){return this.#y}}
class D extends C{} class E extends D{}
T('pub_get',function(n){var c=new C,s=0;for(var i=0;i<n;i++)s+=c.pub;return s});
T('priv_get',C.get);T('priv_set',C.set);T('priv_rmw',C.rmw);T('priv_in',C.has);T('priv_method',C.priv);T('priv_getter',C.acc);
T('meth_read',function(n){var c=new C,s=0;for(var i=0;i<n;i++)s+=c.read();return s});
T('meth_inc',function(n){var c=new C,s=0;for(var i=0;i<n;i++)s=c.inc();return s});
T('inst_true',function(n){var c=new C,s=0;for(var i=0;i<n;i++)if(c instanceof C)s++;return s});
T('inst_deep',function(n){var c=new E,s=0;for(var i=0;i<n;i++)if(c instanceof C)s++;return s});
T('inst_false',function(n){var c={},s=0;for(var i=0;i<n;i++)if(c instanceof C)s++;return s});
T('inst_prim',function(n){var s=0;for(var i=0;i<n;i++)if(i instanceof C)s++;return s});
T('inst_builtin',function(n){var s=0,a=[];for(var i=0;i<n;i++)if(a instanceof Array)s++;return s});
