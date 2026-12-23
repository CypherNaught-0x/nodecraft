## 2026-12-22 · A running ComfyUI job shows its preview under the card

**Under the card, not in it.** A card reserves room for a preview from what is saved in the
project, never from what is on screen, so that ports and wires stay where they are. An image card
has no such room before its first result, and after it that room shows the result. The picture of
a running job is therefore drawn below the card's status line, over other cards, in one place for
every kind of card. It can't be mistaken for the result or saved as one.

**View state, like the sound preview.** The picture travels as `JobProgress::Running.partial` and
ends in `JobView::picture`, beside `JobView::preview` for sounds
([2026-10-23](2026-10-23-streamed-speech-previews.md) has the same shape). It isn't in the document, its
history or autosave, and it is dropped when the job ends or tries again.

**Asked for only where it is looked at.** The run says it wants previews
(`RunLimits::stream_previews`) and the host's socket says it shows pictures (`Feeds::pictures`).
Only then is the server asked to make them and told that this client reads pictures that name
their prompt. The method is `auto`, whatever the server was started with: that is what ComfyUI's
own editor sends when its preview setting is automatic.

**Never on the wrong card.** Older servers send a picture without saying whose it is. It is shown
only when exactly one tracked prompt is running; otherwise it is dropped.

**Since changed:** the picture is in the card, where its result will be; see
[a card's state is on the card](2026-12-22-a-cards-state-is-on-the-card.md).
