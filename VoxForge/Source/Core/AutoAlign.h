#pragma once

#include "VocalTypes.h"

namespace vf
{

/** Result of an automatic lyrics-to-notes alignment. */
struct AutoAlignResult
{
    int syllables = 0;     // syllables in the lyrics (explicit "-" holds included)
    int notes = 0;         // notes in the aligned range (after splits)
    int holds = 0;         // notes that continue the previous syllable ("-", melisma)
    int splits = 0;        // long notes split because the lyrics had more syllables than notes
    int merges = 0;        // syllables that had to share a note (still more syllables than notes)
    int anchored = 0;      // vocal replacement: syllables placed where the singer sang them (unchanged)
    juce::String summary() const;
};

/** Auto-Alignment Mode: splits lyrics into syllables and maps each one onto the notes from
    firstNote on, with "-" holds where there are more notes than syllables.

    The mapping is a dynamic-programming alignment that prefers natural phrasing:
      - lyric lines start where melodic phrases start (after rests), holds never bridge rests;
      - melismas fall on word endings and line endings, a repeated pitch starts a new syllable;
      - with more syllables than notes, the longest notes are split first, and only then do two
        syllables of the same word share a note.
    Vocal replacement: notes carry the syllables recognised in the stem (Note::srcLyric). A typed
    syllable is pulled onto the note where that syllable was sung, so unchanged words keep the
    original articulation and only edited words are re-synthesised.

    Lines in the text (newlines) are used as phrase hints; hap-py, "-" and [phonemes] work as in
    applyLyricsToNotes. Notes before firstNote are not touched. */
AutoAlignResult autoAlignLyrics (VocalProject& project, const juce::String& lyrics, int firstNote = 0);

} // namespace vf
