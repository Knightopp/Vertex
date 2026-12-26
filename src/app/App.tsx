import "@/styles/global.css";

import { Toaster } from "@/components/ui/toaster";
import { createRoot } from "react-dom/client";
import { Toaster as Sonner } from "@/components/ui/sonner";
import { TooltipProvider } from "@/components/ui/tooltip";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { BrowserRouter, Routes, Route } from "react-router-dom";
import Index from "@/pages/Index";
import Stats from "@/pages/Stats";
import Discovery from "@/pages/Discovery";
import Apps from "@/pages/Apps";
import Collections from "@/pages/Collections";
import Settings from "@/pages/Settings";
import Remote from "@/pages/Remote";
import Wishlist from "@/pages/Wishlist";
import NotFound from "@/pages/NotFound";
import OAuthRedirect from "@/pages/OAuthRedirect";
import AgentOverlay from "@/features/agent/components/AgentOverlay";
import AgentCommandBar from "@/features/agent/components/AgentCommandBar";
import { UpdateManager } from "@/components/layout/UpdateManager";
import { WhatsNewModal } from "@/components/layout/WhatsNewModal";
import { useSettingsStore } from "@/stores/settings-store";
import { processManager } from "@/services/ProcessManager";
import { sessionManager } from "@/services/SessionManager";
import { syncManager } from "@/services/SyncManager";
import { libraryManager } from "@/services/LibraryManager";
import { agentCore, registerAgentActions } from "@/services/agent/AgentCore";
import { trayManager } from "@/services/TrayManager";

// Initialize low-resource tray manager
trayManager.init();

// Synchronously register all agent actions before React boots
registerAgentActions();

import React, { useEffect } from "react";
import { useAuthStore } from "@/stores/auth-store";
import Auth from "@/pages/Auth";

const queryClient = new QueryClient();

// Run a one-time migration to fix sync bugs and deduplicate library
try {
  const library = JSON.parse(localStorage.getItem("vazorism_library") || "[]");
  let modified = false;
  
  const steamIdsSeen = new Map<string, any>();
  const exePathsSeen = new Map<string, any>();
  const deduplicatedLibrary: any[] = [];

  library.forEach((entry: any) => {
    // 1. Fix incorrect application type from cloud sync
    if (entry.type === "application" && (entry.provider === "steam" || (!entry.executablePath && entry.playtimeTotal > 0))) {
      entry.type = "game";
      modified = true;
    }

    // 2. Deduplicate Steam Games
    let steamId = null;
    if (entry.metadata?.steamAppId) steamId = entry.metadata.steamAppId.toString();
    else if (entry.provider === "steam" && entry.providerGameId) steamId = entry.providerGameId.toString();

    // 3. Deduplicate Local Apps/Games
    let exePath = entry.executablePath ? entry.executablePath.toLowerCase() : null;

    let isDuplicate = false;
    let existingEntry = null;

    if (steamId && steamIdsSeen.has(steamId)) {
      isDuplicate = true;
      existingEntry = steamIdsSeen.get(steamId);
    } else if (exePath && exePathsSeen.has(exePath)) {
      isDuplicate = true;
      existingEntry = exePathsSeen.get(exePath);
    }

    if (isDuplicate && existingEntry) {
      modified = true;
      // Merge playtimes and sessions into the existing entry, keep the one that was kept
      existingEntry.playtimeTotal = Math.max(existingEntry.playtimeTotal || 0, entry.playtimeTotal || 0);
      if (entry.sessions && entry.sessions.length > 0) {
        existingEntry.sessions = [...(existingEntry.sessions || []), ...entry.sessions];
      }
      if (entry.executablePath && !existingEntry.executablePath) {
        existingEntry.executablePath = entry.executablePath;
      }
    } else {
      deduplicatedLibrary.push(entry);
      if (steamId) steamIdsSeen.set(steamId, entry);
      if (exePath) exePathsSeen.set(exePath, entry);
    }
  });

  if (modified) {
    localStorage.setItem("vazorism_library", JSON.stringify(deduplicatedLibrary));
  }
} catch (e) {
  console.error("Failed to run library type migration", e);
}

// Initialize global app settings on startup
useSettingsStore.getState().initialize();
useAuthStore.getState().initialize();

import { type } from '@tauri-apps/plugin-os';
import { getCurrentWindow } from '@tauri-apps/api/window';

if (type() !== "android" && type() !== "ios") {
  sessionManager.init();
} else {
  // Mobile specific initialization
  const setMobileImmersive = async () => {
    try {
      await getCurrentWindow().setFullscreen(true);
    } catch (e) {
      console.error("Failed to set fullscreen on mobile", e);
    }
  };
  setMobileImmersive();
}

syncManager.init();

const AuthGuard = ({ children }: { children: React.ReactNode }) => {
  const { session, profile, user, isLocalMode, isLoading } = useAuthStore();

  useEffect(() => {
    const isAuthenticated = (session || isLocalMode || user) && profile;
    if (isAuthenticated) {
      libraryManager.autoEnrichMissingGames();
      
      // Only run process polling on PC
      if (type() !== "android" && type() !== "ios") {
        processManager.startPolling();
        agentCore.init().catch(console.error);

        // Instant offline welcome greeting immediately on boot
        const hour = new Date().getHours();
        const greeting =
          hour < 12 ? "Good morning" :
          hour < 18 ? "Good afternoon" : "Good evening";
        const name = profile?.username || user?.user_metadata?.full_name || "Player";
        const body = `${greeting}, ${name}.`;

        const fireNotif = () => {
          try {
            new Notification("Vertex", { body, silent: true });
          } catch (_) {}
        };

        if ("Notification" in window) {
          if (Notification.permission === "granted") {
            fireNotif();
          } else if (Notification.permission !== "denied") {
            Notification.requestPermission().then((perm) => {
              if (perm === "granted") fireNotif();
            });
          }
        }
      }
    }
  }, [session, isLocalMode, user?.id, profile?.username]);

  if (isLoading) {
    return (
      <div className="flex h-screen w-full items-center justify-center bg-[#09090B]">
        <div className="h-8 w-8 animate-spin rounded-full border-2 border-white/20 border-t-white" />
      </div>
    );
  }

  if (!session && !isLocalMode && !user) {
    return <Auth />;
  }

  return (
    <>
      {children}
    </>
  );
};

import { DiscordPresenceListener } from "@/components/layout/DiscordPresenceListener";
import { useAgentStore } from "@/stores/agent-store";
import { listen } from "@tauri-apps/api/event";
import { isTauriEnvironment } from "@/lib/tauri-ipc";

const AppContent = () => {
  const { isCommandInterfaceOpen, setCommandInterfaceOpen } = useAgentStore();

  useEffect(() => {
    if (!isTauriEnvironment()) return;
    let unlisten: (() => void) | undefined;
    listen("agent-toggle", () => {
      useAgentStore.getState().setCommandInterfaceOpen(
        !useAgentStore.getState().isCommandInterfaceOpen
      );
    }).then((fn) => { unlisten = fn; }).catch(console.error);
    return () => { unlisten?.(); };
  }, []);

  // If this window is the agent command bar, render it directly without auth
  if (new URLSearchParams(window.location.search).get('w') === 'cmd') {
    // Make the window body transparent so the frosted glass effect works
    document.documentElement.style.background = 'transparent';
    document.body.style.background = 'transparent';
    const root = document.getElementById('root');
    if (root) root.style.background = 'transparent';
    return <AgentCommandBar />;
  }

  // If this window is the agent overlay / welcome popup, render it directly with transparency
  if (new URLSearchParams(window.location.search).get('w') === 'overlay' || window.location.pathname === '/agent-overlay') {
    document.documentElement.style.background = 'transparent';
    document.body.style.background = 'transparent';
    const root = document.getElementById('root');
    if (root) root.style.background = 'transparent';
    return (
      <TooltipProvider>
        <Sonner />
        <AgentOverlay />
      </TooltipProvider>
    );
  }
  
  return (
    <>
      <QueryClientProvider client={queryClient}>
        <TooltipProvider>
          <Toaster />
          <UpdateManager />
          <WhatsNewModal />
          <Sonner />
          <AuthGuard>
            <BrowserRouter>
              <DiscordPresenceListener />
              <Routes>
                <Route path="/" element={<Index />} />
                <Route path="/apps" element={<Apps />} />
                <Route path="/discovery" element={<Discovery />} />
                <Route path="/stats" element={<Stats />} />
                <Route path="/wishlist" element={<Wishlist />} />
                <Route path="/settings" element={<Settings />} />
                <Route path="/remote" element={<Remote />} />
                <Route path="/library" element={<Collections />} />
                <Route path="/auth/redirect" element={<OAuthRedirect />} />
                <Route path="/agent-overlay" element={<AgentOverlay />} />
                <Route path="*" element={<NotFound />} />
              </Routes>
            </BrowserRouter>
          </AuthGuard>
        </TooltipProvider>
      </QueryClientProvider>
      
      {isCommandInterfaceOpen && (
        <div className="fixed inset-0 z-[9999] pointer-events-auto">
          <AgentCommandBar embedded onClose={() => setCommandInterfaceOpen(false)} />
        </div>
      )}
    </>
  );
};

createRoot(document.getElementById("root")!).render(<AppContent />);
