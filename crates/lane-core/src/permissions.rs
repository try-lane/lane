use serde::{Deserialize, Serialize};

/// Permission required by a core action.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    /// Read-only public information (app info, version list).
    Public,
    AccountsRead,
    AccountsManage,
    InstancesRead,
    InstancesManage,
    Network,
    GameLaunch,
    /// Acting as a third-party account provider (handles credentials).
    AccountsProvide,
    /// Dedicated plugin pages mounted as tabs in the sidebar rail.
    UiPages,
    /// Click-through launch animation overlay, removed automatically.
    UiOverlay,
    /// Full-window custom launcher interface (isolated sandboxed shell, zero built-in CSS).
    UiShell,
    /// Scoped per-plugin key/value storage inside the launcher data directory.
    Storage,
    /// Read and write non-executable files inside instance directories.
    InstanceFiles,
    /// Override Discord Rich Presence text while a game is running.
    RichPresence,
    /// Spawning arbitrary processes or raw filesystem access (never granted to addons).
    Process,
    /// Launcher self-management (switching themes, approving addons, safe recovery).
    /// Built-in UI only; never grantable to an addon.
    Internal,
}

/// Permission tiers displayed when installing an extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// Visuals only, no executable code.
    Theme,
    /// UI slots and read-only data.
    Interface,
    /// Mutates launcher state or makes declared network requests.
    Function,
    /// High-trust capabilities such as third-party credentials.
    Extended,
}

/// Trust badge of an extension package.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trust {
    Official,
    Verified,
    Community,
}

impl Permission {
    pub fn tier(self) -> Tier {
        use Permission::*;
        match self {
            Public => Tier::Theme,
            AccountsRead | InstancesRead | UiPages | UiOverlay | UiShell | Storage => {
                Tier::Interface
            }
            AccountsManage | InstancesManage | InstanceFiles | Network | GameLaunch
            | RichPresence => Tier::Function,
            AccountsProvide | Process | Internal => Tier::Extended,
        }
    }

    /// Permissions no plugin may request regardless of trust badge.
    pub fn reserved(self) -> bool {
        matches!(self, Permission::Internal | Permission::Process)
    }
}
