<script lang="ts">
  import { room, route, busy, assistantUrl, guestRoom, guestToken } from './state';
  import { navigate } from './router';
  import { loadVisitor } from './avatar';
  const local=document.body.dataset.local==='true';
  // The nav shows the player's face instead of a "You" label, and "Sign in"
  // to visitors without a session. The last answer is remembered, so the bar
  // does not change under the pointer while the server is asked again.
  const SEEN='gamenight_signed_in';
  const remembered=()=>{try{return localStorage.getItem(SEEN)==='1';}catch{return false;}};
  let face: string | null = null;
  let account=local || remembered();
  const refreshVisitor=async()=>{
    const visitor=await loadVisitor(local);
    face=visitor.face;
    if(local || visitor.signedIn===null)return;
    account=visitor.signedIn;
    try{if(account)localStorage.setItem(SEEN,'1');else localStorage.removeItem(SEEN);}catch{ /* Private browsing. */ }
  };
  void refreshVisitor();
  window.addEventListener('gamenight-profile-ready',()=>void refreshVisitor());
  // Signing in or out may happen in another tab, such as the emailed link.
  document.addEventListener('visibilitychange',()=>{if(!document.hidden)void refreshVisitor();});
  window.addEventListener('pageshow',event=>{if(event.persisted)void refreshVisitor();});
  // The sign-in page returns to the page it was opened from. From the
  // homepage it goes on to the player instead (login.js, afterLogin).
  function rememberPage(){
    if(location.pathname.startsWith('/auth/'))return;
    try{
      if(location.pathname==='/' || location.pathname==='/index.html')localStorage.removeItem('gamenight_after_login');
      else localStorage.setItem('gamenight_after_login',JSON.stringify({path:location.pathname+location.search,until:Date.now()+15*60*1000}));
    }catch{ /* Private browsing: sign-in ends at the player. */ }
  }
  // The website hosts in the browser (WebGPU) at /play/; without WebGPU, or in
  // the local desktop app, Host leads to the download page instead.
  const browserHost='gpu' in navigator;
  const hostHref=document.body.dataset.local==='true'?'https://splitscreen.club/host':(browserHost?'/play/':'/host');
  const hostTitle=hostHref==='/play/'?'Host a room on this computer, right in your browser':'Host a room';
  // On an Android phone or tablet the menu leads with installing the app.
  const android=/Android/i.test(navigator.userAgent) && document.body.dataset.local!=='true';
  const appApk='https://github.com/ontola/splitscreen-club/releases/download/app-latest/gamenight.apk';
  let leaveDialog: HTMLDialogElement;
  let menuDialog: HTMLDialogElement;
  function openLeave() {
    menuDialog.close();
    leaveError='';
    leaveDialog.showModal();
  }
  let leaving = false;
  let leaveError = '';
  async function leave() {
    leaving=true; leaveError='';
    try {
      const local=document.body.dataset.local==='true';
      let path='/v1/pairing/unlink';
      const headers: Record<string,string>={'Content-Type':'application/json'};
      if(local){
        const player=localStorage.getItem('gamenight_bound_player');
        if(!player)throw Error('Open You to refresh your controller connection, then try again.');
        path='/api/player-links/'+encodeURIComponent(player)+'/unlink';
      }else if(guestToken()){
        path='/v1/rooms/guest/leave';
        headers['X-GameNight-Room-Token']=guestToken()!;
      }else{
        const session=await fetch('/auth/session',{cache:'no-store'});
        if(!session.ok)throw Error('Please sign in again before leaving the room.');
        headers['X-GameNight-CSRF']=(await session.json()).csrf;
      }
      const response=await fetch(path,{method:'POST',headers,body:'{}',signal:AbortSignal.timeout(10000)});
      if(!response.ok)throw Error('Could not leave the room. Please try again.');
      const wasGuest=!!guestToken();
      sessionStorage.removeItem('gamenight_guest_v1');guestRoom.set(false);
      localStorage.removeItem('gamenight_bound_player');
      window.dispatchEvent(new Event('gamenight-room-left'));
      window.updateRoomNavigation?.(false);
      leaveDialog.close();
      window.showToast(wasGuest?'You left the room.':'You left the room. Your saved player is kept.');
    }catch(error){leaveError=error instanceof Error?error.message:'Could not leave the room.';}
    finally{leaving=false;}
  }
  async function join() {
    if(document.body.dataset.local!=='true'){window.location.assign('/app/');return;}
    await navigate('/studio#join');
    const button=document.getElementById('qr-open');
    const dialog=document.getElementById('qr-scanner') as HTMLDialogElement;
    if(button && dialog && !dialog.open)button.click();
  }
</script>
<nav class="site-nav" class:in-room={$room===true} aria-label="Main navigation" aria-busy={$busy}>
  <a class="site-logo" href="/"><img src="/web/icon.svg" alt="" width="32" height="32"><span><span class="brand-game">Splitscreen</span><span class="brand-night">.Club</span></span></a>
  <div class="site-links">
    <a href="/catalog" aria-current={($route.startsWith('/catalog') || $route.startsWith('/games/'))?'page':undefined}>Games</a>
    <a class="site-desktop-link" href="/docs" aria-current={$route==='/docs' || $route.startsWith('/docs/')?'page':undefined}>Docs</a>
    <a class="site-desktop-link" href="https://discord.gg/c8tyuajp4Q" target="_blank" rel="noopener" title="Chat with players and developers on Discord">Discord</a>
    {#if !account}<a class="site-sign-in" href="/auth/login" onclick={rememberPage} aria-current={$route.startsWith('/auth/login')?'page':undefined}>Sign in</a>{/if}
    {#if account || face}<a class="site-you" href={local?'/studio':'/app/#/you'} aria-label="You" title="You" aria-current={$route.startsWith('/studio') && !$route.includes('#session')?'page':undefined}>
      {#if face}<img src={face} alt="" width="34" height="34">{:else}<svg width="28" height="28" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M9 10h.01M15 10h.01M9 15c1.7 1.3 4.3 1.3 6 0"/></svg>{/if}
    </a>{/if}
    <a href="/app/#/room?section=playlist" hidden={$room!==true || $guestRoom} aria-current={$route==='/studio#session'?'page':undefined}>Playlist</a>
    {#if $room===true && $assistantUrl}
      <a href={$assistantUrl} aria-current={$route==='/agent'?'page':undefined}>Assistant</a>
    {/if}
  </div>
  <div class="site-room-actions">
    <a class="site-host site-desktop-action" href={hostHref} aria-current={$route==='/host'?'page':undefined} title={hostTitle}>Host</a>
    <button class="btn-primary site-join" data-room-join hidden={$room===true} onclick={join}>Join</button>
    <button class="btn-primary site-desktop-action" data-room-leave hidden={$room!==true} onclick={openLeave}>Leave room</button>
    <button class="site-menu-toggle" aria-label="Open menu" aria-haspopup="dialog" onclick={()=>menuDialog.showModal()}>
      <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M4 7h16M4 12h16M4 17h16"/></svg>
    </button>
  </div>
</nav>
<dialog class="site-menu-dialog" aria-labelledby="site-menu-title" bind:this={menuDialog} onclick={(event)=>{if(event.target===menuDialog)menuDialog.close();}}>
  <div class="site-menu-heading"><h2 id="site-menu-title">Menu</h2><button aria-label="Close menu" onclick={()=>menuDialog.close()}>×</button></div>
  <nav aria-label="More navigation">
    {#if android}<a class="site-menu-app" href={appApk} onclick={()=>menuDialog.close()}>Install the app <span aria-hidden="true">↓</span></a>{/if}
    {#if !account}<a href="/auth/login" onclick={()=>{rememberPage();menuDialog.close();}}>Sign in <span aria-hidden="true">→</span></a>{/if}
    <a class="site-menu-tab" href="/catalog" aria-current={($route.startsWith('/catalog') || $route.startsWith('/games/'))?'page':undefined} onclick={()=>menuDialog.close()}>Games <span aria-hidden="true">→</span></a>
    <a class="site-menu-tab" href={local?'/studio':'/app/#/you'} onclick={()=>menuDialog.close()}>You <span aria-hidden="true">→</span></a>
    <a href="/docs" aria-current={$route==='/docs' || $route.startsWith('/docs/')?'page':undefined} onclick={()=>menuDialog.close()}>Docs <span aria-hidden="true">↗</span></a>
    <a href={document.body.dataset.local==='true'?'https://splitscreen.club/developers':'/developers'} aria-current={$route==='/developers' || $route.startsWith('/developers/')?'page':undefined} onclick={()=>menuDialog.close()}>Developer portal <span aria-hidden="true">→</span></a>
    <a href={hostHref} aria-current={$route==='/host'?'page':undefined} onclick={()=>menuDialog.close()}>Host a room <span aria-hidden="true">→</span></a>
    <a href="https://discord.gg/c8tyuajp4Q" target="_blank" rel="noopener" onclick={()=>menuDialog.close()}>Discord <span aria-hidden="true">↗</span></a>
    {#if $room===true}<button class="site-menu-leave" onclick={openLeave}>Leave room <span aria-hidden="true">→</span></button>{/if}
  </nav>
</dialog>
<dialog class="leave-room-dialog" bind:this={leaveDialog} oncancel={(event)=>{if(leaving)event.preventDefault();}} onclick={(event)=>{if(event.target===leaveDialog && !leaving)leaveDialog.close();}}>
  <section>
    <h2>Leave this room?</h2>
    <p>{$guestRoom?'You can scan the QR on the TV to join again.':'Your saved player and drawings will stay with you.'}</p>
    {#if leaveError}<p role="alert">{leaveError}</p>{/if}
    <div class="leave-room-dialog-actions">
      <button disabled={leaving} onclick={()=>leaveDialog.close()}>Stay</button>
      <button class="btn-primary" disabled={leaving} onclick={leave}>{leaving?'Leaving…':'Leave room'}</button>
    </div>
  </section>
</dialog>
