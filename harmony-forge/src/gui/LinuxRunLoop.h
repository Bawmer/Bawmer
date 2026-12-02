// HarmonyForge — Linux only: adapts the host's Steinberg::Linux::IRunLoop to VSTGUI's run loop.
// Adapted from VSTGUI's vst3editor.cpp (BSD-3-Clause, Steinberg Media Technologies).
#pragma once

#if defined(__linux__)

#include "base/source/fobject.h"
#include "pluginterfaces/gui/iplugview.h"
#include "vstgui/lib/platform/platform_x11.h"
#include "vstgui/lib/platform/linux/irunloop.h"

#include <vector>

namespace hf::gui {

class HostRunLoop : public VSTGUI::IRunLoop, public VSTGUI::AtomicReferenceCounted
{
public:
    explicit HostRunLoop (Steinberg::FUnknown* host) : runLoop (host) {}

    bool registerEventHandler (int fd, VSTGUI::IEventHandler* handler) final
    {
        if (!runLoop)
            return false;
        auto h = Steinberg::owned (new EventHandler ());
        h->handler = handler;
        if (runLoop->registerEventHandler (h, fd) != Steinberg::kResultTrue)
            return false;
        events.push_back (h);
        return true;
    }
    bool unregisterEventHandler (VSTGUI::IEventHandler* handler) final
    {
        if (!runLoop)
            return false;
        for (auto it = events.begin (); it != events.end (); ++it)
            if ((*it)->handler == handler)
            {
                runLoop->unregisterEventHandler (*it);
                events.erase (it);
                return true;
            }
        return false;
    }
    bool registerTimer (uint64_t interval, VSTGUI::ITimerHandler* handler) final
    {
        if (!runLoop)
            return false;
        auto h = Steinberg::owned (new TimerHandler ());
        h->handler = handler;
        if (runLoop->registerTimer (h, interval) != Steinberg::kResultTrue)
            return false;
        timers.push_back (h);
        return true;
    }
    bool unregisterTimer (VSTGUI::ITimerHandler* handler) final
    {
        if (!runLoop)
            return false;
        for (auto it = timers.begin (); it != timers.end (); ++it)
            if ((*it)->handler == handler)
            {
                runLoop->unregisterTimer (*it);
                timers.erase (it);
                return true;
            }
        return false;
    }

private:
    struct EventHandler : Steinberg::Linux::IEventHandler, public Steinberg::FObject
    {
        VSTGUI::IEventHandler* handler {nullptr};
        void PLUGIN_API onFDIsSet (Steinberg::Linux::FileDescriptor) override
        {
            if (handler)
                handler->onEvent ();
        }
        DELEGATE_REFCOUNT (Steinberg::FObject)
        DEFINE_INTERFACES
            DEF_INTERFACE (Steinberg::Linux::IEventHandler)
        END_DEFINE_INTERFACES (Steinberg::FObject)
    };
    struct TimerHandler : Steinberg::Linux::ITimerHandler, public Steinberg::FObject
    {
        VSTGUI::ITimerHandler* handler {nullptr};
        void PLUGIN_API onTimer () final
        {
            if (handler)
                handler->onTimer ();
        }
        DELEGATE_REFCOUNT (Steinberg::FObject)
        DEFINE_INTERFACES
            DEF_INTERFACE (Steinberg::Linux::ITimerHandler)
        END_DEFINE_INTERFACES (Steinberg::FObject)
    };
    std::vector<Steinberg::IPtr<EventHandler>> events;
    std::vector<Steinberg::IPtr<TimerHandler>> timers;
    Steinberg::FUnknownPtr<Steinberg::Linux::IRunLoop> runLoop;
};

} // namespace hf::gui

#endif
