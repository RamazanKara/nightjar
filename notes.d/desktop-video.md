## desktop
- SDR pictures keep their brightness while an HDR stream starts.
- On a Mac, a late picture no longer makes the video jump backwards. Frame generation recovers if VideoToolbox stops answering.
- On Linux, closing a stream after a PyroWave decoder stall no longer frees graphics resources the decoder may still need.
- On a Mac, 10-bit video keeps playing if hardware decoding stops and software decoding takes over.
