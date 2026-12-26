function T(name,f){var b=1e9,r;for(var j=0;j<4;j++){var t=Date.now();r=f(500000);b=Math.min(b,Date.now()-t)}console.log(name+' '+b+' '+r)}
function add(a,b){return a+b} function dbl(x){return x*2} var o={v:3,inc:function(d){return this.v+d}}; var sc=0; function tick(){sc++;return sc}
class P{constructor(x,y){this.x=x;this.y=y} get sum(){return this.x+this.y} get half(){return this.x*0.5} get self(){return this.x}}
var p=new P(3,4), lit={a:1,get b(){return this.a+1}};
T('direct',function(n){var s=0;for(var i=0;i<n;i++)s+=add(i,1)|0;return s});
T('call',function(n){var s=0;for(var i=0;i<n;i++)s+=add.call(null,i,1)|0;return s});
T('call_this',function(n){var s=0,f=o.inc;for(var i=0;i<n;i++)s+=f.call(o,1);return s});
T('call_scope',function(n){var s=0;for(var i=0;i<n;i++)s=tick.call(null);return s>0});
T('apply2',function(n){var s=0,a=[1,2];for(var i=0;i<n;i++)s+=add.apply(null,a);return s});
T('apply_lit',function(n){var s=0;for(var i=0;i<n;i++)s+=add.apply(null,[i,2])|0;return s});
T('getter_class',function(n){var s=0;for(var i=0;i<n;i++)s+=p.sum;return s});
T('getter_dbl',function(n){var s=0;for(var i=0;i<n;i++)s+=p.half;return s});
T('getter_own',function(n){var s=0;for(var i=0;i<n;i++)s+=lit.b;return s});
T('getter_pair',function(n){var s=0;for(var i=0;i<n;i++)s+=p.sum+p.sum;return s});
T('getter_big',function(n){var q={get z(){var t=0;for(var k=0;k<20;k++)t+=k;return t}},s=0;for(var i=0;i<n/10;i++)s+=q.z;return s});
