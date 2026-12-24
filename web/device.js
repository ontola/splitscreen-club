// Names the device before the page paints, so the homepage can lead with what
// fits it. [data-on] elements list the devices they are for (marketing.css).
(()=>{
  const ua=navigator.userAgent;
  document.documentElement.dataset.device=
    /Android/i.test(ua)?'android':
    /iPhone|iPad|iPod/.test(ua)||(/Macintosh/.test(ua)&&navigator.maxTouchPoints>1)?'ios':
    /Windows/.test(ua)?'windows':/Macintosh/.test(ua)?'mac':'other';
})();
