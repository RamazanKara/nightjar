# Test clips

Three clips made for the native decoders, all from FFmpeg's own test pictures (`lavfi`):

- `av1-global-motion.mp4`: a zoom, which libaom describes with global motion. `ffmpeg -f lavfi -i "mandelbrot=size=256x256:rate=30:start_scale=0.6:end_scale=0.6,zoompan=z='1+0.03*on':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d=1:s=128x128:fps=30,format=yuv420p" -frames:v 3 z.y4m`, then `aomenc --good --lag-in-frames=0 --cpu-used=0 --enable-global-motion=1 --end-usage=q --cq-level=63 --error-resilient=1 --kf-max-dist=9999`, the first two pictures.
- `hevc-wpp-35-rows.mp4`: one picture of 35 block rows with wavefronts, so 34 entry points. `ffmpeg -f lavfi -i testsrc2=size=64x560:rate=30,format=yuv420p -frames:v 1 w.y4m`, then `x265 --ctu 16 --max-tu-size 16 --wpp --qp 45 --frame-threads 1 --no-info`.
- `hevc-two-long-term.mp4`: from the third picture on, each predicts from the two before it as long-term references, the nearer one first. `ffmpeg -f lavfi -i "testsrc2=s=256x144:r=30,format=yuv420p,noise=alls=6:allf=t,rotate=0.05*n:fillcolor=gray" -frames:v 8 -c:v libx265 -x265-params ref=2:bframes=0:no-temporal-mvp=1:keyint=250:min-keyint=250:scenecut=0:crf=40:wpp=0:frame-threads=1:info=0:weightp=0`, then the short-term sets in the slice headers rewritten to long-term entries.

`av1-hdr-two-parts.obu`: the first four HDR pictures of the host's NVENC test (its own drawn picture, NVIDIA L4), with each `OBU_FRAME` split at the end of its header into a frame header with its stop bit and a tile group, and the metadata put between the two.

The other clips' commands are in the commits that added them.
