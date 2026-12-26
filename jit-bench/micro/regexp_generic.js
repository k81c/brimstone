function T(name,n,f){var b=1e9,r;for(var j=0;j<3;j++){var t=Date.now();r=f(n);b=Math.min(b,Date.now()-t)}console.log(name+' '+b+' '+r)}
var text='';for(var i=0;i<200;i++)text+='The quick brown fox jumps over item'+i+' at price $'+(i*1.25).toFixed(2)+' on 2026-0'+(i%9+1)+'-1'+(i%10)+'; ';
T('split_re',200,function(n){var s=0;for(var i=0;i<n;i++)s+=text.split(/;\s*/).length;return s});
T('split_ws',100,function(n){var s=0;for(var i=0;i<n;i++)s+=text.split(/\s+/).length;return s});
T('matchAll',50,function(n){var s=0;for(var i=0;i<n;i++)for(var m of text.matchAll(/(\w+) (\w+)/g))s+=m[1].length;return s});
T('replace_fn',200,function(n){var s=0;for(var i=0;i<n;i++)s+=text.replace(/\$(\d+)\.(\d+)/g,function(m,a,b){return b}).length;return s});
T('replace_dollar',200,function(n){var s=0;for(var i=0;i<n;i++)s+=text.replace(/(\d{4})-(\d\d)-(\d\d)/g,'$3/$2/$1').length;return s});
