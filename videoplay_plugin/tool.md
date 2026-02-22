#### 安装视频播放

* 安装

相关依赖

```
sudo apt update
sudo apt install -y build-essential git cmake libssl-dev libpcre3-dev zlib1g-dev ffmpeg
```

下载原代码

```

git clone https://github.com/ossrs/srs.git
cd srs/trunk

```

编译

```
./configure
make -j$(nproc)
```

相关的一些配置

```

max_connections     10000;
daemon              off;

http_server {
    enabled         on;
    listen          8080;                  # HTTP 端口
    dir             ./objs/nginx/html;     # HLS 文件输出目录
}

vhost __defaultVhost__ {
    hls {
        enabled     on;                     # 开启 HLS
    }

    play {
        gop_cache_max_frames 2500;         # GOP 缓存优化
    }
}

```

运行

```
./objs/srs -c conf/srs.conf
```


* 安装ffmpeg
```
sudo apt update
sudo apt install -y ffmpeg
```


* 视频解析

执行视频解析命令

```
mkdir -p ./objs/nginx/html/vod
ffmpeg -i ./doc/source.200kbps.768x320.flv \
  -c:v copy -c:a copy \
  -hls_time 10 \
  -hls_list_size 0 \
  -hls_segment_filename ./objs/nginx/html/vod/video-%03d.ts \
  ./objs/nginx/html/vod/video.m3u8

```

对应视频地址

```
http://ip:8080/vod/video.m3u8
```
