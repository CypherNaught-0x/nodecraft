## 2026-12-24 · Neighbouring frames share a decode, and Reverse has sound

Every frame an action took from a video started FFmpeg, found the keyframe before it and decoded up
to it. Reverse did that for each frame of the video: 36 frames of a 720p clip took 7 s that one run
decodes in 0.2 s.

- **One run gives exactly what many did.** A request is a list of times, not a range and a step,
  because actions round each time to a frame. For each time it gives the first frame at or after it,
  as a single request does, also where the frame rate changes or two times fall on one frame. Tests
  compare the two byte for byte.
- **Only for times close together.** Past two seconds apart, finding the next keyframe is cheaper
  than decoding what lies between.
- **Reverse is bounded by memory, then aligned to keyframes.** A stretch holds at most 128 MiB of
  frames and ends at a keyframe when one is near enough. A keyframe interval can be hundreds of
  frames, too many to hold at once.
- **A failed run isn't an error.** The frames it didn't deliver are asked for one by one, and that
  says what is wrong with them.
- **Sound is added afterwards**, to a finished picture that is copied as it is. The pictures come
  through a pipe, and feeding a second input to the same run could make one wait for the other.
- **Old Reverse cards stay silent.** New cards keep the sound. A card without the setting shows
  Silence, does what it always did, and its result stays fresh.
