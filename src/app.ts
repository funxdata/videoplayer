declare const videojs:any;
var player = videojs('my-video');
  
player.src({
    src: 'http://192.168.1.7:8080/vod/video.m3u8',
    type: 'application/x-mpegURL'
});
player.play();