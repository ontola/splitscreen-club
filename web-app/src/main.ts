import { mount } from 'svelte';
import Navigation from './Navigation.svelte';
import { startRouter, navigate } from './router';
import './toast.js';
import PlaytestFeedback from './PlaytestFeedback.svelte';
import { startAnalytics } from './analytics';
import { signedIn, assistantUrl, playtestFeedback, guestRoom, guestToken } from './state';
startAnalytics();
const shell=document.getElementById('site-shell');
if(shell){
  startRouter();
  shell.replaceChildren();
  mount(Navigation,{target:shell});
  mount(PlaytestFeedback,{target:shell});
  const scannedRoom=new URLSearchParams(location.search).get('r');
  if(scannedRoom && /^[A-Z2-9]{6}$/.test(scannedRoom)){
    sessionStorage.setItem('gamenight_room_code',scannedRoom);
    void navigate('/studio');
  }
  const local=document.body.dataset.local==='true' || (document.body.classList.contains('studio-page') && document.body.dataset.cloud!=='true');
  if(local){document.body.dataset.local='true';signedIn.set(true);}
  async function refreshRoom(){
    try{
      const id=localStorage.getItem('gamenight_profile_id');
      if(local && !id){window.updateRoomNavigation?.(false);return;}
      const guest=local?null:guestToken();
      guestRoom.set(!!guest);
      const response=await fetch(local?'/api/profiles/'+encodeURIComponent(id!)+'/session':'/v1/rooms/status',{cache:'no-store',headers:guest?{'X-GameNight-Room-Token':guest}:{},signal:AbortSignal.timeout(10000)});
      if(response.status===401){if(!local)signedIn.set(false);window.updateRoomNavigation?.(false);return;}
      if(!response.ok)return;
      const state=await response.json();
      if(!local)signedIn.set(!guest);
      window.updateRoomNavigation?.(local?!!state.linked:state.status==='connected');
      // A host advertises its assistant; standalone local servers need not have one.
      assistantUrl.set(!guest && state.assistant_url === '/agent' ? '/agent' : '');
      const asked=state.playtest_feedback;
      playtestFeedback.set(!local && !guest && asked && typeof asked.game==='string' && typeof asked.title==='string' && typeof asked.version==='string' ? {game:asked.game,title:asked.title,version:asked.version} : null);
    }catch{ /* Keep known state during a transient network failure. */ }
  }
  window.addEventListener('gamenight-guest-change',()=>void refreshRoom());
  void refreshRoom();
  setInterval(()=>{if(!document.hidden)void refreshRoom();},3000);
  document.addEventListener('visibilitychange',()=>{if(!document.hidden)void refreshRoom();});
}
