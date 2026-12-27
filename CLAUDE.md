# content-creator

Makes short vertical clips for YouTube, Instagram and TikTok from our own recordings: it takes Sunday's recording, picks short passages, adds subtitles and b-roll, and prepares each clip for publishing.

## What the owner decided (27.12.2026, zbynekdrlik/airuleset#1600)

- The order, in the owner's words: "chcem novy projekt na dev1 ktory bude editovat nase nahravky, mozme ho nazvat content-creator a vlastne on zoberie zo strih snv nahravku z nedele z edituje kratke pasaze dorobi titulky a broll a spravi z toho vyralne reelska ktore potom vydame na yt instagream tiktok"
- The repository is public.

## Rules of this project

- Recordings, transcripts, finished clips, logins and keys never go into the repository. People are seen and heard in them, and the repository is public. They stay in this account, outside the checkout.
- Nothing is published without the owner's yes to that clip. Before it he gets a link to the finished clip and the text that would go with it.
- Every picture, video and piece of music that is not ours needs a licence that allows this use; the clip's record says where each one comes from.
- strih-snv is a live production computer. This project reads finished recordings from it and changes nothing there. dcontroller's plan of events says when it is in use: `GET https://dcontroller.newlevel.media/api/events`; while `stop` is true, nothing is done there.

## This computer

- `dev1` is full all day (zbynekdrlik/airuleset#1596). Heavy work runs one job at a time with `nice`, and on the graphics card where it can (RTX 2070 SUPER, 8 GB, shared with other projects). Tests run on GitHub's machines.
- The disk is short: one Sunday can be tens of GB. Cut what a clip needs, then delete the copy of the recording.

## What exists already, to look at before writing anything

- `presenter` follows the sermon live and has its words as text.
- `songplayer` and `restreamer` work with YouTube; `restreamer` sends the service there.
- The stacks in `~/.claude/rules/house-stack.md`: `wstack` for a page, `astack` for sound, `vstack` for video on the card.

## Playbook router

None yet. An area gets a file in `.claude/rules/` when there is something the code cannot show.
