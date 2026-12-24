// Fills the homepage shelf with the covers of the games in the store, so it
// never lags behind the catalog. Demos stay out, as in the store itself.
(async()=>{
  const shelf=document.getElementById('home-shelf');
  if(!shelf)return;
  try{
    const response=await fetch('/v1/catalog');
    if(!response.ok)throw Error('catalog '+response.status);
    const data=await response.json();
    const games=(Array.isArray(data)?data:data.games).filter(game=>game.listing!=='demo'&&game.cover);
    if(!games.length)throw Error('no covers');
    shelf.append(...games.map(game=>{
      const item=document.createElement('li'),link=document.createElement('a'),cover=document.createElement('img');
      link.href='/catalog#game='+encodeURIComponent(game.id);
      cover.src=game.cover;cover.alt=game.title;cover.width=360;cover.height=480;cover.decoding='async';
      link.append(cover);item.append(link);
      return item;
    }));
  }catch{shelf.closest('.shelf').hidden=true;}
})();
