let total=0;
for(let k=0;k<200;k++){const f=new Function('n','let s=0;for(let i=0;i<n;i++)s+=i*'+(k+1)+';return s;');total+=f(5000);}
console.log(total);
