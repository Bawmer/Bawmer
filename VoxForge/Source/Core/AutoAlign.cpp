#include "AutoAlign.h"
#include "Lyrics.h"

#include <cmath>
#include <limits>

namespace vf
{

juce::String AutoAlignResult::summary() const
{
    juce::String s;
    s << syllables << " syllables on " << notes << " notes";
    if (holds > 0)    s << ", " << holds << " held (-)";
    if (splits > 0)   s << ", " << splits << " long note" << (splits > 1 ? "s" : "") << " split";
    if (merges > 0)   s << ", " << merges << " syllable" << (merges > 1 ? "s" : "") << " doubled up (add notes for them)";
    if (anchored > 0) s << ", " << anchored << " kept where the singer sang them";
    return s;
}

namespace
{
    struct Item
    {
        juce::String text;
        juce::StringArray phonemes;
        bool hold = false;              // explicit "-" in the lyrics
        bool wordStart = true, wordEnd = true, lineStart = false, lineEnd = false;
    };

    juce::String norm (const juce::String& s)
    {
        return s.toLowerCase().retainCharacters ("abcdefghijklmnopqrstuvwxyz");
    }

    enum class Src { none, hold, text };
    Src srcKind (const Note& n)
    {
        if (! n.fromSource) return Src::none;
        const auto l = n.srcLyric.trim();
        if (l == "-") return Src::hold;
        return norm (l).isEmpty() ? Src::none : Src::text;
    }

    std::vector<Item> parse (const juce::String& text, bool& multiLine)
    {
        std::vector<Item> items;
        int lines = 0;
        for (auto& line : juce::StringArray::fromLines (text))
        {
            auto syls = lyricsToSyllables (line);
            if (syls.empty()) continue;
            ++lines;
            const size_t first = items.size();
            for (auto& s : syls)
            {
                Item it;
                it.text = s.isHold ? juce::String ("-") : s.text;
                it.phonemes = s.phonemes;
                it.hold = s.isHold;
                it.wordStart = s.wordStart || s.isHold;
                items.push_back (it);
            }
            items[first].lineStart = true;
            items.back().lineEnd = true;
        }
        for (size_t i = 0; i < items.size(); ++i)
            items[i].wordEnd = items[i].hold || i + 1 == items.size() || items[i + 1].wordStart || items[i + 1].hold;
        multiLine = lines > 1;
        return items;
    }

    /** Splits a note into two halves (source timing split proportionally). */
    void splitNote (std::vector<Note>& notes, size_t k)
    {
        Note a = notes[k];
        Note b = a;
        a.lengthBeats *= 0.5;
        b.startBeat = a.startBeat + a.lengthBeats;
        b.lengthBeats = a.lengthBeats;
        if (a.fromSource && a.srcEndSec > a.srcStartSec)
        {
            const double mid = 0.5 * (a.srcStartSec + a.srcEndSec);
            a.srcEndSec = mid;
            b.srcStartSec = mid;
            b.srcLyric = srcKind (a) == Src::text ? juce::String ("-") : a.srcLyric;   // second half of a sung syllable is its hold
        }
        b.selected = false;
        notes[k] = a;
        notes.insert (notes.begin() + (std::ptrdiff_t) k + 1, b);
    }
}

AutoAlignResult autoAlignLyrics (VocalProject& p, const juce::String& lyrics, int firstNote)
{
    AutoAlignResult res;
    p.sortNotes();
    bool multiLine = false;
    auto items = parse (lyrics, multiLine);
    const size_t first = (size_t) juce::jlimit (0, (int) p.notes.size(), firstNote);
    if (items.empty() || first >= p.notes.size()) return res;
    res.syllables = (int) items.size();

    auto& notes = p.notes;
    auto scopeCount = [&] { return notes.size() - first; };

    // ---- 1. more syllables than notes: split the longest notes ----------------------------
    while (items.size() > scopeCount())
    {
        size_t best = notes.size();
        double bestLen = 0.0;
        for (size_t k = first; k < notes.size(); ++k)
        {
            const double sec = p.beatsToSeconds (notes[k].lengthBeats);
            if (notes[k].lengthBeats >= 0.25 && sec >= 0.2 && notes[k].lengthBeats > bestLen) { bestLen = notes[k].lengthBeats; best = k; }
        }
        if (best == notes.size()) break;
        splitNote (notes, best);
        ++res.splits;
    }

    // ---- 2. still too many: let two syllables share a note (same word first, shortest pair) --
    while (items.size() > scopeCount() && items.size() > 1)
    {
        size_t best = items.size();
        int bestScore = std::numeric_limits<int>::max();
        for (size_t k = 0; k + 1 < items.size(); ++k)
        {
            if (items[k].hold || items[k + 1].hold) continue;
            const int score = (items[k + 1].wordStart ? 1000 : 0) + (items[k + 1].lineStart ? 5000 : 0)
                              + items[k].phonemes.size() + items[k + 1].phonemes.size();
            if (score < bestScore) { bestScore = score; best = k; }
        }
        if (best == items.size()) break;
        auto& a = items[best];
        const auto& b = items[best + 1];
        a.text << (b.wordStart ? " " : "") << b.text;
        a.phonemes.addArray (b.phonemes);
        a.wordEnd = b.wordEnd;
        a.lineEnd = a.lineEnd || b.lineEnd;
        items.erase (items.begin() + (std::ptrdiff_t) best + 1);
        ++res.merges;
    }
    if (items.size() > scopeCount()) items.resize (scopeCount());   // only explicit holds left over

    const int S = (int) items.size();
    const int M = (int) scopeCount();
    res.notes = M;
    if ((juce::int64) S * M > 40000000)              // absurdly long song: plain one-syllable-per-note
    {
        applyLyricsToNotes (notes, lyrics, (int) first);
        p.lyricsText = lyrics;
        return res;
    }

    // ---- 3. dynamic-programming alignment -----------------------------------------------------
    auto gapSec = [&] (int j) -> double     // rest before scope note j
    {
        if (j == 0) return first == 0 ? 10.0 : p.beatsToSeconds (notes[first].startBeat - notes[first - 1].endBeat());
        const auto& prev = notes[first + (size_t) j - 1];
        return p.beatsToSeconds (notes[first + (size_t) j].startBeat - prev.endBeat());
    };
    std::vector<double> gap ((size_t) M);
    for (int j = 0; j < M; ++j) gap[(size_t) j] = gapSec (j);
    auto rest   = [&] (int j) { return gap[(size_t) j] >= 0.2; };
    auto phrase = [&] (int j) { return gap[(size_t) j] >= 0.6; };

    auto holdCost = [&] (int j, const Item& it)
    {
        const auto& n = notes[first + (size_t) j];
        const auto& prev = notes[first + (size_t) j - 1];
        double c = 0.0;
        if (phrase (j)) c += 12.0;
        else if (rest (j)) c += 4.0;
        if (n.pitch == prev.pitch && gap[(size_t) j] > 0.03) c += 1.5;   // re-struck note = new syllable
        else if (n.pitch != prev.pitch && gap[(size_t) j] <= 0.03) c -= 0.3;  // legato run = melisma
        if (! it.wordEnd) c += 0.8;
        if (it.lineEnd) c -= 0.6;
        switch (srcKind (n)) { case Src::hold: c -= 3.0; break; case Src::text: c += 3.0; break; default: break; }
        return c;
    };
    auto startCost = [&] (int j, const Item& it)
    {
        const auto& n = notes[first + (size_t) j];
        double c = 0.0;
        if (it.hold)
        {
            if (j > 0) c += holdCost (j, it);
            return c;
        }
        if (multiLine)
        {
            if (it.lineStart) c += (j == 0 || phrase (j)) ? -2.0 : (rest (j) ? -0.5 : 3.0);
            else if (phrase (j)) c += 3.0;
        }
        else if (phrase (j) && ! it.wordStart) c += 3.0;
        if (rest (j) && ! it.wordStart) c += 1.5;           // a word split across a rest
        switch (srcKind (n))
        {
            case Src::text: if (norm (n.srcLyric) == norm (it.text)) c -= 6.0; break;
            case Src::hold: c += 3.0; break;
            default: break;
        }
        return c;
    };

    const double inf = std::numeric_limits<double>::infinity();
    std::vector<double> prevRow ((size_t) S, inf), row ((size_t) S, inf);
    std::vector<unsigned char> isStart ((size_t) M * (size_t) S, 0);
    prevRow[0] = startCost (0, items[0]);
    isStart[0] = 1;
    for (int j = 1; j < M; ++j)
    {
        std::fill (row.begin(), row.end(), inf);
        // item i can only be on note j if i <= j and the remaining items fit: S-1-i <= M-1-j
        const int lo = juce::jmax (0, S - (M - j)), hi = juce::jmin (S - 1, j);
        for (int i = lo; i <= hi; ++i)
        {
            const double h = prevRow[(size_t) i] < inf ? prevRow[(size_t) i] + holdCost (j, items[(size_t) i]) : inf;
            const double s = i > 0 && prevRow[(size_t) i - 1] < inf ? prevRow[(size_t) i - 1] + startCost (j, items[(size_t) i]) : inf;
            if (s <= h) { row[(size_t) i] = s; isStart[(size_t) j * S + i] = 1; }
            else row[(size_t) i] = h;
        }
        std::swap (row, prevRow);
    }

    // backtrack: owner item of every note
    std::vector<int> owner ((size_t) M, 0);
    std::vector<bool> starts ((size_t) M, false);
    for (int j = M - 1, i = S - 1; j >= 0; --j)
    {
        owner[(size_t) j] = i;
        starts[(size_t) j] = isStart[(size_t) j * S + i] != 0;
        if (starts[(size_t) j]) --i;
        if (i < 0) i = 0;
    }

    // ---- 4. write the result -----------------------------------------------------------------
    for (int j = 0; j < M; ++j)
    {
        auto& n = notes[first + (size_t) j];
        const auto& it = items[(size_t) owner[(size_t) j]];
        if (starts[(size_t) j] && ! it.hold)
        {
            if (srcKind (n) == Src::text && norm (n.srcLyric) == norm (it.text))
            {
                n.lyric = n.srcLyric;            // identical to what was sung: keep the original sound
                ++res.anchored;
            }
            else n.lyric = it.text;
            n.phonemes = it.phonemes.joinIntoString (" ");
            n.wordStart = it.wordStart;
        }
        else
        {
            n.lyric = "-";
            n.phonemes = {};
            n.wordStart = false;
            ++res.holds;
        }
    }
    p.lyricsText = lyrics;
    return res;
}

} // namespace vf
