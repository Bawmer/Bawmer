#pragma once

#include <functional>
#include <juce_audio_processors/juce_audio_processors.h>

namespace lumen
{
/** Factory presets (compiled in) + user presets (XML files in the user's app-data folder). */
class PresetManager
{
public:
    explicit PresetManager (juce::AudioProcessorValueTreeState& state);

    juce::StringArray getPresetNames() const;  // factory first, then user
    int getNumFactoryPresets() const noexcept;
    bool loadPreset (int index);
    bool savePreset (const juce::String& name);   // user preset (overwrites same name)
    bool deletePreset (int index);                // user presets only
    bool isFactory (int index) const noexcept { return index >= 0 && index < getNumFactoryPresets(); }
    // The current preset is remembered by name, not by list position: positions shift whenever a
    // user preset is added or deleted (also by another instance).
    int getCurrentIndex() const;               // -1 if it is not in the list (deleted, other computer)
    void setCurrentIndex (int index);          // sessions saved by 1.0.0 (does not load values)
    juce::String getCurrentKey() const;        // "factory:<name>", "user:<name>" or empty
    void setCurrentKey (const juce::String& key); // restoring a session (does not load values)
    bool isCurrentUserPreset() const { return getCurrentKey().startsWith ("user:"); }
    bool userPresetExists (const juce::String& name) const;
    std::function<void()> onBeginLoad, onEndLoad; // let the processor make a load one undo step
    juce::String getCurrentName() const;
    void refreshUserPresets();

    static juce::File getUserPresetDirectory();

private:
    struct FactoryPreset
    {
        juce::String name;
        std::vector<std::pair<juce::String, float>> values; // anything not listed = default
    };

    juce::String keyFor (int index) const; // call with the lock held
    void applyValues (const std::vector<std::pair<juce::String, float>>& values);

    juce::AudioProcessorValueTreeState& state;
    std::vector<FactoryPreset> factory;
    juce::Array<juce::File> userFiles;
    juce::String currentKey;
    juce::CriticalSection lock; // hosts may save / restore sessions on another thread
};
} // namespace lumen
