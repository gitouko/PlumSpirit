# The musical clipboard

PlumSpirit copies notes, clips, controller events and master volume points between
windows and projects through the Windows clipboard, under the registered format
`PlumSpirit.MusicalClipboard.v1`. The format name never changes; the payload carries its
own version. Integers are little endian. `var` is an unsigned LEB128 number in its
shortest form.

A plain text line is published beside the music, so the paste shortcut reaches the
program. Notes that Spiderweb or Domino can hold are also offered in their formats.

## Payload

| Bytes | Field |
|---|---|
| 8 | `PLUMCLIP` |
| 2 | version: 1, 2 (clips with a loop) or 3 |
| 1 | content: 1 notes, 2 clips, 3 controller events, 4 master volume |
| 1 | 0 |
| 4 | length of the whole payload; 0 in version 3 |
| 4 | timebase, as in a MIDI file header |
| 8 | song tick of the first copied item |
| 8 | version 3 only: length of the whole payload |
| … | body |
| 4 | CRC-32 of everything before it |

The body starts with one byte (1 for a 256-key project). Lists begin with their count
(`var`). A note is start (difference to the previous start), length, four attribute
bytes, subchannel and group. All ticks are 64-bit, so a copy can span any part of a
song. Version 3 has version 2's body.

PlumSpirit up to v1.4.2 reads versions 1 and 2 up to 4,000,000 notes, 16,384 clips,
1,000,000 events, 65,536 subchannels or groups, and 64 MB. A copy within those sizes is
still written as version 1 or 2, byte for byte. Anything larger is version 3, which older
versions refuse.

## Compression

A payload larger than an eighth of the free memory is compressed (zlib) when that saves
an eighth of its size. Smaller ones are not: compressing takes several times as long as
everything else a copy does.

| Bytes | up to 64 MB unpacked | larger |
|---|---|---|
| 8 | `PLUMZLIB` | `PLUMZL64` |
| unpacked length | 4 bytes | 8 bytes |
| length with this header | 4 bytes | 8 bytes |
| … | zlib stream | zlib stream |

A compressed copy is packed while it is written; its full size never exists in memory.

## Reading

The clipboard is untrusted input. A reader checks the declared length against the block
Windows reports, refuses a compressed payload that promises more than deflate can hold,
takes memory as data arrives, and accepts a count only if the bytes that follow can hold
that many items. Lengths, order, note ranges, references and the checksum are verified
before anything is pasted.

## Sizes

There is no limit in the format or in PlumSpirit. Windows sets none either; a copy needs
free memory for its written form about twice while it is published. Settings →
Performance / Memory offers optional limits for notes, size and duration.

Spiderweb Notes and Domino's format are offered for up to 1,000,000 notes. Domino's ends at
tick 2,147,483,647 and has no keys above 127. A copy past those bounds still pastes into
PlumSpirit whole.
