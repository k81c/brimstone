function T(name,f){var b=1e9,r;for(var j=0;j<4;j++){var t=Date.now();r=f(1000000);b=Math.min(b,Date.now()-t)}console.log(name+' '+b+' '+r)}
var tx='the quick brown fox jumps over the lazy dog',ar=[1,2,3,4,5,6,7,8];
function M(name,body){T(name,new Function('x','a','return function(n){var s=0;for(var i=0;i<n;i++){'+body+'}return s}')(tx,ar))}
M('sqrt','s+=Math.sqrt(i)');M('round','s+=Math.round(i/3)');M('sign','s+=Math.sign(i)');M('clz32','s+=Math.clz32(i)');M('imul','s=Math.imul(s,31)+i|0');
M('max','s+=Math.max(i,7)');M('min_dbl','s+=Math.min(i/3,1000.5)');M('random','s+=Math.random()<2?1:0');
M('fromCharCode','s+=String.fromCharCode(65+(i&15)).length');M('charAt','s+=x.charAt(i%40)==="e"?1:0');M('indexOf','s+=x.indexOf("lazy")');M('includes','s+=x.includes("fox")?1:0');
M('startsWith','s+=x.startsWith("the")?1:0');M('endsWith','s+=x.endsWith("dog")?1:0');M('slice','s+=x.slice(4,9).length');M('substring','s+=x.substring(4,9).length');
M('isArray','s+=Array.isArray(a)?1:0');M('arrIndexOf','s+=a.indexOf(i&7)');M('arrIncludes','s+=a.includes(i&7)?1:0');M('arrSlice','s+=a.slice(1,4).length');
