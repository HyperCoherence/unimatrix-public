# Images, Files, and Image Delivery

How a picture an agent shows, or one you send, reaches an App: what is kept, which copies are made, what a phone fetches, and why the settings are what they are.

## From the agent to the App

An agent shows a screenshot, a diagram or a render with the `show_image` tool: the path of a PNG, JPEG, GIF or WebP file of up to 4 MB, and a caption. The Bridge Service judges the file by its first bytes, not its name, and keeps an untouched copy in its data folder (`images/<conversation>/`), so the picture outlasts the agent's file.

- **In the conversation** a picture is a clickable tag, and a thumbnail in a strip. It also goes on the conversation's [whiteboard](whiteboard.md) with a number, which the conversation then shows in place of the tag and the strip. A press opens the picture full screen, and zooming in brings the original.
- **Pictures you send**, those put on a whiteboard, and boards sent with a message are kept and copied the same way. [Pictures and files](using-unimatrix.md#conversations) says how to send them.
- **Text files** sent with a message, up to 4 MB each, go as they are, with no smaller copy.
- **Terminal sessions** can't display images yet.
- **Files**, in the side menu after History and under **More** on a phone, lists every picture agents have shown on all paired machines, newest first (`GET /v1/images`), with a count of new ones and a link back to the conversation.

## The rule

As soon as the Bridge Service keeps a picture, it makes two smaller copies beside the original:

| Copy | What it is | When an App fetches it |
|---|---|---|
| **Thumbnail** | WebP, quality 80, long side at most 256 px | For every picture |
| **Display copy** | WebP, quality 90, long side at most 1600 px | For pictures of the last week, and when one is opened |
| **Original** | The file as the agent gave it | When you zoom in |

- Both copies are scaled with Lanczos and use libwebp's sharp colour conversion (`use_sharp_yuv`). Transparency is kept and metadata is dropped. A picture smaller than the limit keeps its size.
- **An animated picture** is sent as it is. Its thumbnail is the first frame.
- **A copy that would be no smaller** than the original is replaced by the original.
- **A picture that can't be read** has no thumbnail, and the original stands in for its display copy.

An App asks for `GET /v1/cards/<conversation>/images/<id>`, with `/thumb` or `/display` for a smaller copy, and each answer carries the copy's SHA-256.

## On the device

The App keeps what it fetched in its own folder, `received/`, each copy under its SHA-256. It compares the hash when a copy arrives and every time it is read, and fetches a damaged one again. So a picture that was fetched opens at once, also while its machine is off.

- **Fetched ahead:** while the App is open, it fetches every thumbnail and the last week's display copies, one at a time, so Files and the conversations open without waiting. A machine that doesn't answer is left until the next round, and a copy a machine doesn't have is not asked for again for a day. A closed App fetches nothing.
- **Kept:** thumbnails stay. Display copies and originals go seven days after they were last opened, and sooner when they take more than 100 MB together. The machine still has the original, so anything cleaned out can be fetched again.
- **Waiting:** the App waits up to 60 seconds for a thumbnail or a display copy and up to 180 seconds for an original. When it knows that the machine is off, it looks only on the device and says so at once.

## What it means on a phone

Most pictures agents show are screenshots and renders of about 1 MB, and some have 3 to 4 MB. A display copy has about 120 KB in the middle and a thumbnail about 7 KB, so the display copies together take about 88 % less than their originals.

An answer is base64 in JSON, then sealed and base64 again, so on its way through the Task Hub a copy takes about 1.78 times its size. On a link of 1 Mbit/s, measured with an Android emulator:

| | Time to open |
|---|---|
| Thumbnail | 0.1 to 0.3 s |
| Display copy of a picture of 1 to 2 MB | 0.8 to 1.9 s |
| Display copy of a picture of nearly 4 MB | 5.6 s |
| Original of 1.6 MB | 25 s |
| Original of 3.9 MB | 59 s |
| A copy already on the device | up to 0.1 s |

Answers from one machine arrive one after the other, so while a large original comes in over a slow link, that machine's other answers wait behind it.

## Why these settings

The settings come from encoding about 120 screenshots and renders in every candidate format and scoring each copy against its original with SSIMULACRA2. On that scale 90 and above can't be told apart at normal viewing distance, 80 is very high quality, and 70 is high. The rule had to keep every single picture at 80 or above.

With the long side at 1600 px:

| Candidate | Pictures at 80 or above | Lowest score | Median size |
|---|---|---|---|
| PNG, optimised | 100 % | 100 | 958 KB |
| WebP, lossless | 100 % | 100 | 829 KB |
| JPEG 90, 4:4:4 | 100 % | 82.0 | 248 KB |
| JPEG 90, 4:2:0 | 26 % | 66.5 | 190 KB |
| WebP 90 | 66 % | 73.7 | 114 KB |
| WebP 85, sharp | 85 % | 75.1 | 94 KB |
| **WebP 90, sharp** | **100 %** | **80.9** | **120 KB** |

- **Sharp colour:** JPEG 4:2:0 and ordinary WebP store colour at half the resolution, which smears coloured text and edges, and screenshots are full of both. Sharp conversion keeps WebP's small size and corrects most of it.
- **1600 px** is about the largest the App draws a picture, on a desktop at 150 % as on a phone, so nothing is enlarged. At 2048 px the median is 160 KB for detail nobody sees before zooming in.
- **One setting for all:** picking the smallest good format for each picture would save about 20 % more, at the price of some ten encodes and scores for each.
- **Thumbnails** score about 81 in the middle. Tiny text can't survive at 256 px in any format.
- **Zooming in brings the original,** because up close a difference can be found somewhere in every compressed picture.
- **Made ahead:** a display copy takes about 0.4 s to make and a thumbnail 0.07 s, so both are ready before the first App asks.

## Measuring it again

Try it on pictures of your own before you change a setting or an encoder:

```bash
cargo run --release -p unimatrix-bridge-core --example image_bakeoff -- <images folder> <out.csv>
cargo run --release -p unimatrix-bridge-core --example copy_timing -- <copy of an images folder>
```

- `image_bakeoff` reads the folder, encodes every picture as every candidate, and writes one line for each with its size, time and score. A smaller copy is scored against the original scaled to the same size, so the score is the encoding's alone, and a transparent picture is judged on white, as the App shows it. Expect about ten minutes for a hundred pictures on a computer with 32 threads.
- `copy_timing` times both copies of each picture. It wants the layout of the Bridge Service's `images` folder and removes the smaller copies already in it, so give it a copy of that folder.
- The `ssimulacra2` crate agreed with libjxl's reference program within 0.23 points on the lowest-scoring pictures.
- JPEG is read back with `jpeg-decoder`, because the `image` crate's own reader (zune-jpeg 0.5) misreads the 4:2:0 files `jpeg-encoder` writes. Browsers read them correctly.
