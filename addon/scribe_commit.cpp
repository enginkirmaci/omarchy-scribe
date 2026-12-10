// SPDX-License-Identifier: MIT
//
// Scribe's fcitx5 addon: commits text and shows preedit on the focused input
// context over D-Bus. This is the live-typing path on Omarchy, where fcitx5
// owns the input-method seat.

#include <memory>
#include <string>

#include <fcitx-utils/dbus/bus.h>
#include <fcitx-utils/dbus/objectvtable.h>
#include <fcitx-utils/log.h>
#include <fcitx-utils/trackableobject.h>
#include <fcitx/addonfactory.h>
#include <fcitx/addoninstance.h>
#include <fcitx/addonmanager.h>
#include <fcitx/event.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputpanel.h>
#include <fcitx/instance.h>
#include <fcitx/text.h>
#include <fcitx/userinterface.h>

#include "dbus_public.h"

namespace fcitx {
namespace {

FCITX_DEFINE_LOG_CATEGORY(scribeCommitLog, "scribe_commit");

#define SCRIBE_COMMIT_DEBUG() FCITX_LOGC(scribeCommitLog, Debug)
#define SCRIBE_COMMIT_ERROR() FCITX_LOGC(scribeCommitLog, Error)

constexpr char kObjectPath[] = "/scribe";
constexpr char kInterface[] = "io.github.omarchy.Scribe1";

} // namespace

class ScribeCommitModule;

class ScribeCommitService : public dbus::ObjectVTable<ScribeCommitService> {
public:
    explicit ScribeCommitService(ScribeCommitModule *module)
        : module_(module) {}

    bool commitString(const std::string &text);
    bool setPreedit(const std::string &text);

private:
    ScribeCommitModule *module_;

    FCITX_OBJECT_VTABLE_METHOD(commitString, "CommitString", "s", "b");
    FCITX_OBJECT_VTABLE_METHOD(setPreedit, "SetPreedit", "s", "b");
};

class ScribeCommitModule : public AddonInstance {
public:
    explicit ScribeCommitModule(Instance *instance);

    bool commitString(const std::string &text);
    bool setPreedit(const std::string &text);

private:
    void clearPreedit();

    Instance *instance_;
    FCITX_ADDON_DEPENDENCY_LOADER(dbus, instance_->addonManager());
    std::unique_ptr<ScribeCommitService> service_;
    TrackableObjectReference<InputContext> preeditIc_;
    std::unique_ptr<HandlerTableEntry<EventHandler>> focusOutHandler_;
};

ScribeCommitModule::ScribeCommitModule(Instance *instance)
    : instance_(instance) {
    AddonInstance *dbusAddon = dbus();
    dbus::Bus *bus =
        dbusAddon ? dbusAddon->call<IDBusModule::bus>() : nullptr;
    if (!bus) {
        SCRIBE_COMMIT_ERROR()
            << "fcitx5 dbus addon unavailable; /scribe is not exported";
        return;
    }

    auto service = std::make_unique<ScribeCommitService>(this);
    if (!bus->addObjectVTable(kObjectPath, kInterface, *service)) {
        SCRIBE_COMMIT_ERROR()
            << "failed to export " << kInterface << " at " << kObjectPath;
        return;
    }
    service_ = std::move(service);

    focusOutHandler_ =
        instance_->watchEvent<EventType::InputContextFocusOut>(
            EventWatcherPhase::Default, [this](FocusOutEvent &event) {
                if (preeditIc_.get() == event.inputContext()) {
                    clearPreedit();
                }
            });

    SCRIBE_COMMIT_DEBUG() << "exported " << kInterface << " at "
                          << kObjectPath;
}

bool ScribeCommitModule::commitString(const std::string &text) {
    InputContext *ic = instance_->mostRecentInputContext();
    if (!ic || !ic->hasFocus()) {
        return false;
    }

    // A voice preedit on this context is replaced by the commit. Clear it
    // first so the client sees one transition, not two.
    if (preeditIc_.get() == ic) {
        clearPreedit();
    }
    if (!text.empty()) {
        ic->commitString(text);
    }
    return true;
}

bool ScribeCommitModule::setPreedit(const std::string &text) {
    InputContext *ic = instance_->mostRecentInputContext();
    if (!ic || !ic->hasFocus()) {
        return false;
    }

    if (preeditIc_.isValid() && preeditIc_.get() != ic) {
        // Focus moved to another field mid-take. Drop the stale preedit and
        // tell the caller to stop; never retarget silently.
        clearPreedit();
        return false;
    }

    Text preedit;
    if (!text.empty()) {
        preedit.append(text, TextFormatFlag::Underline);
        preedit.setCursor(static_cast<int>(text.size()));
    }

    if (ic->capabilityFlags().test(CapabilityFlag::Preedit)) {
        ic->inputPanel().setClientPreedit(preedit);
        ic->updatePreedit();
    } else {
        ic->inputPanel().setPreedit(preedit);
        ic->updateUserInterface(UserInterfaceComponent::InputPanel);
    }

    preeditIc_ = text.empty()
                     ? TrackableObjectReference<InputContext>()
                     : ic->watch();
    return true;
}

void ScribeCommitModule::clearPreedit() {
    if (!preeditIc_.isValid()) {
        return;
    }
    InputContext *ic = preeditIc_.get();
    Text empty;
    ic->inputPanel().setClientPreedit(empty);
    ic->inputPanel().setPreedit(empty);
    ic->updatePreedit();
    ic->updateUserInterface(UserInterfaceComponent::InputPanel);
    preeditIc_.unwatch();
}

bool ScribeCommitService::commitString(const std::string &text) {
    return module_->commitString(text);
}

bool ScribeCommitService::setPreedit(const std::string &text) {
    return module_->setPreedit(text);
}

class ScribeCommitFactory : public AddonFactory {
public:
    AddonInstance *create(AddonManager *manager) override {
        return new ScribeCommitModule(manager->instance());
    }
};

} // namespace fcitx

FCITX_ADDON_FACTORY_V2(scribe_commit, fcitx::ScribeCommitFactory);
