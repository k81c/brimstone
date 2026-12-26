function T(name,f){var b=1e9,r;for(var j=0;j<4;j++){var t=Date.now();r=f(1000000);b=Math.min(b,Date.now()-t)}console.log(name+' '+b+' '+r)}
for (const C of [Int8Array,Uint8Array,Uint8ClampedArray,Int16Array,Uint16Array,Int32Array,Uint32Array,Float32Array,Float64Array]) {
  T('read_'+C.name,new Function('C','return function(n){var a=new C(1024),s=0;for(var k=0;k<1024;k++)a[k]=k*3;for(var i=0;i<n;i++)s+=a[i&1023];return s}')(C));
  T('write_'+C.name,new Function('C','return function(n){var a=new C(1024);for(var i=0;i<n;i++)a[i&1023]=i;return a[77]}')(C));
}
T('rmw_f64',function(n){var a=new Float64Array(1024);for(var i=0;i<n;i++)a[i&1023]+=0.5;return a[3]});
T('u32_big',function(n){var a=new Uint32Array(16),s=0;a.fill(4000000000);for(var i=0;i<n;i++)s+=a[i&15];return s});
T('len_loop',function(n){var a=new Uint8Array(1000),s=0;for(var k=0;k<n/1000;k++)for(var i=0;i<a.length;i++)s+=a[i]+1;return s});
T('arr_read',function(n){var a=[],s=0;for(var k=0;k<1024;k++)a[k]=k;for(var i=0;i<n;i++)s+=a[i&1023];return s});
T('arr_write',function(n){var a=[];for(var k=0;k<1024;k++)a[k]=k;for(var i=0;i<n;i++)a[i&1023]=i;return a[77]});
