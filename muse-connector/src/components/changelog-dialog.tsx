import { Fragment, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ChevronDown, ChevronUp, ExternalLink, RefreshCw, X } from "lucide-react";
import { useLanguage, type Language } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Spinner } from "@/components/ui/spinner";
import { AppTooltip } from "@/components/ui/tooltip";

interface ChangelogResponse {
  markdown: string;
  source: "remote" | "bundled" | string;
  synced_at: string | null;
  remote_url: string;
}

interface BulletNode {
  text: string;
  children: string[];
}

interface SectionNode {
  title: string;
  items: BulletNode[];
}

interface ReleaseNode {
  version: string;
  date: string | null;
  sections: SectionNode[];
}

interface MonthGroup {
  key: string;
  label: string;
  releases: ReleaseNode[];
}

type ChangeCategory = "security" | "fix" | "added" | "release" | "improved";

interface TimelineRow {
  category: ChangeCategory;
  sectionTitle: string;
  isFirstInSection: boolean;
  item: BulletNode;
}

const PAGE_SIZE = 6;
const LOAD_MORE_MARGIN_PX = 220;
const SCROLL_SPY_OFFSET_PX = 80;
const SEEN_LATEST_STORAGE_KEY = "muselink.changelog.seenLatestVersions";

const fallbackRemoteUrls = {
  "zh-CN": "https://github.com/Aenvo/MuseLink/blob/main/CHANGELOG.md",
  en: "https://github.com/Aenvo/MuseLink/blob/main/CHANGELOG.en.md",
  ja: "https://github.com/Aenvo/MuseLink/blob/main/CHANGELOG.ja.md",
  ko: "https://github.com/Aenvo/MuseLink/blob/main/CHANGELOG.ko.md",
} as const;

const categoryStyles: Record<
  ChangeCategory,
  {
    variant: "danger" | "warning" | "info" | "secondary";
    badgeClass?: string;
    dotClass: string;
    labelKey: "安全" | "修复" | "新增" | "发布" | "优化";
  }
> = {
  security: {
    variant: "danger",
    dotClass: "bg-status-error",
    labelKey: "安全",
  },
  fix: {
    variant: "warning",
    badgeClass: "bg-banner-sandbox-bg",
    dotClass: "bg-status-warning",
    labelKey: "修复",
  },
  added: {
    variant: "info",
    dotClass: "bg-link-accent",
    labelKey: "新增",
  },
  release: {
    variant: "secondary",
    dotClass: "bg-primary",
    labelKey: "发布",
  },
  improved: {
    variant: "secondary",
    badgeClass: "bg-improve-surface text-improve-foreground",
    dotClass: "bg-status-improve",
    labelKey: "优化",
  },
};

function readSeenLatestVersions(): Set<string> {
  try {
    const raw = window.localStorage.getItem(SEEN_LATEST_STORAGE_KEY);
    if (!raw) return new Set();
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return new Set();
    return new Set(parsed.filter((item): item is string => typeof item === "string" && item.length > 0));
  } catch {
    return new Set();
  }
}

function writeSeenLatestVersions(versions: Set<string>) {
  try {
    const trimmed = Array.from(versions).slice(-20);
    window.localStorage.setItem(SEEN_LATEST_STORAGE_KEY, JSON.stringify(trimmed));
  } catch {
    // Ignore storage quota / privacy mode errors.
  }
}

function normalizeVersion(version: string) {
  return version.trim().replace(/^v/i, "");
}

function formatVersionHeading(version: string) {
  const clean = normalizeVersion(version);
  return clean ? `v${clean}` : version;
}

function formatIsoDate(value?: string | null) {
  if (!value) return null;
  const match = /^(\d{4}-\d{2}-\d{2})/.exec(value.trim());
  return match ? match[1] : null;
}

function formatShortDate(value?: string | null) {
  const iso = formatIsoDate(value);
  return iso ? iso.slice(5) : null;
}

function getMonthKey(value?: string | null) {
  const iso = formatIsoDate(value);
  return iso ? iso.slice(0, 7) : "other";
}

function formatMonthLabel(monthKey: string, language: Language, otherLabel: string) {
  if (monthKey === "other") return otherLabel;
  const match = /^(\d{4})-(\d{2})$/.exec(monthKey);
  if (!match) return monthKey;
  const year = Number(match[1]);
  const month = Number(match[2]);
  try {
    return new Intl.DateTimeFormat(language, {
      year: "numeric",
      month: language === "en" ? "short" : "long",
    }).format(new Date(year, month - 1, 1));
  } catch {
    return monthKey;
  }
}

function classifySection(title: string): ChangeCategory {
  const lower = title.trim().toLowerCase();
  if (!lower) return "improved";
  if (/安全|security|セキュリティ|보안/.test(lower)) return "security";
  if (/修复|fix|修正|수정/.test(lower)) return "fix";
  if (/新增|added|\bnew\b|新機能|追加|추가|신규/.test(lower)) return "added";
  if (/首个版本|initial release|初回リリース|최초 릴리스/.test(lower)) return "release";
  return "improved";
}

function flattenReleaseRows(sections: SectionNode[]): TimelineRow[] {
  const rows: TimelineRow[] = [];
  for (const section of sections) {
    const category = classifySection(section.title);
    section.items.forEach((item, idx) => {
      rows.push({
        category,
        sectionTitle: section.title,
        isFirstInSection: idx === 0,
        item,
      });
    });
  }
  return rows;
}

function isUnreleasedHeading(version: string) {
  const normalized = version.trim().toLowerCase();
  return (
    normalized === "unreleased" ||
    normalized === "未发布" ||
    normalized === "未公開" ||
    normalized === "未リリース" ||
    normalized === "未發布" ||
    normalized === "미출시" ||
    normalized === "미배포"
  );
}

function parseSectionsFromLines(lines: string[]): SectionNode[] {
  const sections: SectionNode[] = [];
  let currentSection: SectionNode | null = null;

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (!trimmed) continue;

    const sectionMatch = /^###\s+(.+)$/.exec(trimmed);
    if (sectionMatch) {
      currentSection = { title: sectionMatch[1].trim(), items: [] };
      sections.push(currentSection);
      continue;
    }

    const bulletMatch = /^(\s*)-\s+(.+)$/.exec(rawLine);
    if (bulletMatch) {
      if (!currentSection) {
        currentSection = { title: "", items: [] };
        sections.push(currentSection);
      }
      const indent = bulletMatch[1].length;
      const text = bulletMatch[2].trim();
      if (indent >= 2 && currentSection.items.length > 0) {
        currentSection.items[currentSection.items.length - 1].children.push(text);
      } else {
        currentSection.items.push({ text, children: [] });
      }
      continue;
    }

    if (!currentSection) {
      currentSection = { title: "", items: [] };
      sections.push(currentSection);
    }
    currentSection.items.push({ text: trimmed, children: [] });
  }

  return sections;
}

function parseChangelogMarkdown(markdown: string): ReleaseNode[] {
  const lines = markdown.replace(/\r\n/g, "\n").split("\n");
  const releases: ReleaseNode[] = [];
  let currentRelease: ReleaseNode | null = null;
  let currentLines: string[] = [];
  let skipRelease = false;

  const flush = () => {
    if (currentRelease) {
      currentRelease.sections = parseSectionsFromLines(currentLines);
      releases.push(currentRelease);
    }
    currentRelease = null;
    currentLines = [];
  };

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    const releaseMatch = /^##\s+\[([^\]]+)\](?:\s*[-–—]\s*(.+))?$/.exec(trimmed);
    if (releaseMatch) {
      flush();
      const version = releaseMatch[1].trim();
      const date = releaseMatch[2]?.trim() || null;
      if (isUnreleasedHeading(version)) {
        skipRelease = true;
        continue;
      }
      skipRelease = false;
      currentRelease = { version, date, sections: [] };
      continue;
    }
    if (!skipRelease && currentRelease) {
      currentLines.push(rawLine);
    }
  }
  flush();
  return releases;
}

function buildFallbackReleaseNode(
  version: string,
  date: string | null | undefined,
  notes: string | null | undefined,
): ReleaseNode {
  const formattedVersion = formatVersionHeading(version);
  const formattedDate = formatIsoDate(date);
  if (notes && notes.trim()) {
    const parsed = parseChangelogMarkdown(notes);
    if (parsed.length > 0) {
      return {
        version: formattedVersion,
        date: parsed[0].date ?? formattedDate,
        sections: parsed[0].sections,
      };
    }
    return {
      version: formattedVersion,
      date: formattedDate,
      sections: parseSectionsFromLines(notes.replace(/\r\n/g, "\n").split("\n")),
    };
  }
  return {
    version: formattedVersion,
    date: formattedDate,
    sections: [],
  };
}

function renderInline(text: string, onOpenLink: (url: string) => void): ReactNode[] {
  const nodes: ReactNode[] = [];
  const tokenRegex = /(\*\*([^*]+)\*\*|`([^`]+)`|\[([^\]]+)\]\(([^)]+)\))/g;
  let lastIndex = 0;
  let match: RegExpExecArray | null;
  let key = 0;

  while ((match = tokenRegex.exec(text)) !== null) {
    if (match.index > lastIndex) {
      nodes.push(<Fragment key={key++}>{text.slice(lastIndex, match.index)}</Fragment>);
    }
    if (match[2] !== undefined) {
      nodes.push(
        <strong key={key++} className="font-medium text-foreground">
          {renderInline(match[2], onOpenLink)}
        </strong>,
      );
    } else if (match[3] !== undefined) {
      nodes.push(
        <code
          key={key++}
          className="rounded bg-muted px-1 py-0.5 font-mono text-[0.78rem] text-foreground [overflow-wrap:anywhere]"
        >
          {match[3]}
        </code>,
      );
    } else if (match[4] !== undefined && match[5] !== undefined) {
      const label = match[4];
      const href = match[5].trim();
      if (/^https?:\/\//i.test(href)) {
        nodes.push(
          <button
            key={key++}
            type="button"
            className="inline cursor-pointer text-foreground/90 underline decoration-muted-foreground/50 underline-offset-4 transition-colors hover:text-foreground hover:decoration-foreground"
            onClick={() => onOpenLink(href)}
          >
            {label}
          </button>,
        );
      } else {
        nodes.push(
          <span key={key++} className="text-foreground">
            {label}
          </span>,
        );
      }
    }
    lastIndex = tokenRegex.lastIndex;
  }

  if (lastIndex < text.length) {
    nodes.push(<Fragment key={key++}>{text.slice(lastIndex)}</Fragment>);
  }
  return nodes;
}

function getViewport(root: HTMLElement | null): HTMLElement | null {
  if (!root) return null;
  return root.querySelector<HTMLElement>('[data-slot="scroll-area-viewport"]');
}

export default function ChangelogDialog({
  open,
  mode,
  onOpenChange,
  currentVersion,
  latestVersion,
  releaseNotes,
  releaseDate,
  canInstallInApp,
  installing,
  onTriggerUpdate,
  onOpenReleases,
  onError,
}: {
  open: boolean;
  mode: "all" | "release";
  onOpenChange: (open: boolean) => void;
  currentVersion: string;
  latestVersion?: string | null;
  releaseNotes?: string | null;
  releaseDate?: string | null;
  canInstallInApp?: boolean;
  installing?: boolean;
  onTriggerUpdate?: () => void;
  onOpenReleases?: () => void;
  onError: (message: string) => void;
}) {
  const { language, t } = useLanguage();
  const [markdown, setMarkdown] = useState("");
  const [remoteUrl, setRemoteUrl] = useState<string>(fallbackRemoteUrls[language]);
  const [syncing, setSyncing] = useState(false);
  const [offlineFallback, setOfflineFallback] = useState(false);
  const [expandedVersions, setExpandedVersions] = useState<Record<string, boolean>>({});
  const [loadedCount, setLoadedCount] = useState(PAGE_SIZE);
  const [activeVersion, setActiveVersion] = useState<string | null>(null);
  const [pendingJumpVersion, setPendingJumpVersion] = useState<string | null>(null);
  const [seenLatestVersions, setSeenLatestVersions] = useState<Set<string>>(() =>
    typeof window !== "undefined" ? readSeenLatestVersions() : new Set(),
  );

  const contentScrollRef = useRef<HTMLDivElement | null>(null);
  const sidebarScrollRef = useRef<HTMLDivElement | null>(null);
  const dialogContentRef = useRef<HTMLDivElement | null>(null);
  const sentinelRef = useRef<HTMLDivElement | null>(null);
  const sectionRefs = useRef<Record<string, HTMLElement | null>>({});
  const sidebarItemRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const ignoreScrollSpyUntilRef = useRef(0);
  const syncGenRef = useRef(0);

  const normalizedCurrentVersion = normalizeVersion(currentVersion);
  const normalizedLatestVersion = latestVersion ? normalizeVersion(latestVersion) : null;
  const hasNewerVersion = Boolean(
    normalizedLatestVersion && normalizedLatestVersion !== normalizedCurrentVersion,
  );

  const markLatestSeen = useCallback((normalizedVer: string) => {
    setSeenLatestVersions((prev) => {
      if (prev.has(normalizedVer)) return prev;
      const next = new Set(prev);
      next.add(normalizedVer);
      writeSeenLatestVersions(next);
      return next;
    });
  }, []);

  useEffect(() => {
    if (!open) {
      syncGenRef.current += 1;
      setSyncing(false);
      setExpandedVersions({});
      setLoadedCount(PAGE_SIZE);
      setActiveVersion(null);
      setPendingJumpVersion(null);
      sectionRefs.current = {};
      sidebarItemRefs.current = {};
    }
  }, [open]);

  const toggleReleaseDetails = useCallback(
    (version: string) => {
      const norm = normalizeVersion(version);
      if (hasNewerVersion && normalizedLatestVersion && norm === normalizedLatestVersion) {
        markLatestSeen(norm);
      }
      setExpandedVersions((prev) => ({ ...prev, [norm]: !prev[norm] }));
    },
    [hasNewerVersion, markLatestSeen, normalizedLatestVersion],
  );

  const syncRemote = useCallback(
    async (requestGen?: number) => {
      if (!isTauri()) return;
      const gen = requestGen ?? ++syncGenRef.current;
      setSyncing(true);
      setOfflineFallback(false);
      try {
        const remote = await invoke<ChangelogResponse>("fetch_remote_changelog", { language });
        if (gen !== syncGenRef.current) return;
        setMarkdown(remote.markdown);
        setRemoteUrl(remote.remote_url);
        setOfflineFallback(false);
      } catch {
        if (gen !== syncGenRef.current) return;
        setOfflineFallback(true);
      } finally {
        if (gen === syncGenRef.current) setSyncing(false);
      }
    },
    [language],
  );

  useEffect(() => {
    if (!open) return;
    const gen = ++syncGenRef.current;
    setRemoteUrl(fallbackRemoteUrls[language]);
    if (!isTauri()) return;

    void invoke<ChangelogResponse>("get_bundled_changelog", { language })
      .then((bundled) => {
        if (gen !== syncGenRef.current) return;
        setMarkdown(bundled.markdown);
        setRemoteUrl(bundled.remote_url);
      })
      .catch(() => undefined);

    void syncRemote(gen);
    return () => {
      if (syncGenRef.current === gen) {
        syncGenRef.current += 1;
      }
    };
  }, [open, language, syncRemote]);

  const parsedReleases = useMemo(() => parseChangelogMarkdown(markdown), [markdown]);

  const allReleases = useMemo(() => {
    if (!hasNewerVersion || !latestVersion || !normalizedLatestVersion) {
      return parsedReleases;
    }
    const alreadyPresent = parsedReleases.some(
      (r) => normalizeVersion(r.version) === normalizedLatestVersion,
    );
    if (alreadyPresent) return parsedReleases;
    return [
      buildFallbackReleaseNode(latestVersion, releaseDate, releaseNotes),
      ...parsedReleases,
    ];
  }, [hasNewerVersion, latestVersion, normalizedLatestVersion, parsedReleases, releaseDate, releaseNotes]);

  const monthGroups = useMemo<MonthGroup[]>(() => {
    const map = new Map<string, MonthGroup>();
    const otherLabel = t("其他");
    for (const release of allReleases) {
      const key = getMonthKey(release.date);
      let group = map.get(key);
      if (!group) {
        group = {
          key,
          label: formatMonthLabel(key, language, otherLabel),
          releases: [],
        };
        map.set(key, group);
      }
      group.releases.push(release);
    }
    return Array.from(map.values());
  }, [allReleases, language, t]);

  const visibleReleases = useMemo(() => {
    if (mode === "all") return allReleases.slice(0, loadedCount);
    if (!latestVersion) return allReleases.slice(0, 1);
    const target = normalizeVersion(latestVersion);
    const matched = allReleases.find((r) => normalizeVersion(r.version) === target);
    if (matched) return [matched];
    return [buildFallbackReleaseNode(latestVersion, releaseDate, releaseNotes)];
  }, [allReleases, latestVersion, loadedCount, mode, releaseDate, releaseNotes]);

  const hasMore = mode === "all" && loadedCount < allReleases.length;

  useEffect(() => {
    if (!open || mode !== "all" || allReleases.length === 0) return;
    setActiveVersion((prev) => {
      if (prev && allReleases.some((r) => r.version === prev)) return prev;
      return allReleases[0].version;
    });
  }, [allReleases, mode, open]);

  const loadMore = useCallback(() => {
    setLoadedCount((prev) => {
      if (prev >= allReleases.length) return prev;
      return Math.min(allReleases.length, prev + PAGE_SIZE);
    });
  }, [allReleases.length]);

  const scrollViewportToRelease = useCallback((version: string) => {
    const viewport = getViewport(contentScrollRef.current);
    const target = sectionRefs.current[version];
    if (!viewport || !target) return false;
    const viewportRect = viewport.getBoundingClientRect();
    const targetRect = target.getBoundingClientRect();
    const nextTop = viewport.scrollTop + (targetRect.top - viewportRect.top) - 12;
    ignoreScrollSpyUntilRef.current = Date.now() + 450;
    viewport.scrollTop = Math.max(0, nextTop);
    return true;
  }, []);

  const handleSelectVersion = useCallback(
    (version: string) => {
      setActiveVersion(version);
      const norm = normalizeVersion(version);
      if (hasNewerVersion && normalizedLatestVersion && norm === normalizedLatestVersion) {
        markLatestSeen(norm);
      }
      const index = allReleases.findIndex((r) => r.version === version);
      if (index === -1) return;
      if (index >= loadedCount) {
        ignoreScrollSpyUntilRef.current = Date.now() + 600;
        setLoadedCount(Math.min(allReleases.length, index + 3));
        setPendingJumpVersion(version);
        return;
      }
      if (!scrollViewportToRelease(version)) {
        setPendingJumpVersion(version);
      }
    },
    [
      allReleases,
      hasNewerVersion,
      loadedCount,
      markLatestSeen,
      normalizedLatestVersion,
      scrollViewportToRelease,
    ],
  );

  useEffect(() => {
    if (!pendingJumpVersion) return;
    const frame = window.requestAnimationFrame(() => {
      if (scrollViewportToRelease(pendingJumpVersion)) {
        setPendingJumpVersion(null);
      }
    });
    return () => window.cancelAnimationFrame(frame);
  }, [allReleases, loadedCount, pendingJumpVersion, scrollViewportToRelease]);

  useEffect(() => {
    if (!open || mode !== "all" || !activeVersion) return;
    const sidebarViewport = getViewport(sidebarScrollRef.current);
    const activeButton = sidebarItemRefs.current[activeVersion];
    if (!sidebarViewport || !activeButton) return;
    const viewportRect = sidebarViewport.getBoundingClientRect();
    const buttonRect = activeButton.getBoundingClientRect();
    const margin = 12;
    if (buttonRect.top < viewportRect.top + margin) {
      sidebarViewport.scrollTop = Math.max(
        0,
        sidebarViewport.scrollTop + (buttonRect.top - viewportRect.top) - margin,
      );
    } else if (buttonRect.bottom > viewportRect.bottom - margin) {
      sidebarViewport.scrollTop =
        sidebarViewport.scrollTop + (buttonRect.bottom - viewportRect.bottom) + margin;
    }
  }, [activeVersion, mode, open]);

  useEffect(() => {
    if (!open || mode !== "all") return;
    const viewport = getViewport(contentScrollRef.current);
    if (!viewport) return;

    let rafId = 0;
    const handleScroll = () => {
      if (rafId) return;
      rafId = window.requestAnimationFrame(() => {
        rafId = 0;
        if (hasMore) {
          const distance = viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight;
          if (distance < LOAD_MORE_MARGIN_PX) {
            loadMore();
          }
        }

        const viewportRect = viewport.getBoundingClientRect();

        if (
          Date.now() >= ignoreScrollSpyUntilRef.current &&
          hasNewerVersion &&
          normalizedLatestVersion &&
          !seenLatestVersions.has(normalizedLatestVersion) &&
          viewport.scrollTop > 8
        ) {
          const latestRelease = visibleReleases.find(
            (r) => normalizeVersion(r.version) === normalizedLatestVersion,
          );
          const latestEl = latestRelease ? sectionRefs.current[latestRelease.version] : null;
          if (latestEl) {
            const rect = latestEl.getBoundingClientRect();
            const isVisibleInViewport =
              rect.bottom > viewportRect.top + 16 && rect.top < viewportRect.bottom - 16;
            if (isVisibleInViewport) {
              markLatestSeen(normalizedLatestVersion);
            }
          }
        }

        if (Date.now() < ignoreScrollSpyUntilRef.current) return;
        let nextActive = visibleReleases[0]?.version ?? null;
        const atBottom =
          !hasMore &&
          visibleReleases.length > 0 &&
          viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight <= 4;
        if (atBottom) {
          nextActive = visibleReleases[visibleReleases.length - 1].version;
        } else {
          for (const release of visibleReleases) {
            const el = sectionRefs.current[release.version];
            if (!el) continue;
            const top = el.getBoundingClientRect().top - viewportRect.top;
            if (top <= SCROLL_SPY_OFFSET_PX) {
              nextActive = release.version;
            } else {
              break;
            }
          }
        }
        if (nextActive) {
          setActiveVersion((prev) => (prev === nextActive ? prev : nextActive));
        }
      });
    };

    viewport.addEventListener("scroll", handleScroll, { passive: true });
    return () => {
      if (rafId) window.cancelAnimationFrame(rafId);
      viewport.removeEventListener("scroll", handleScroll);
    };
  }, [
    hasMore,
    hasNewerVersion,
    loadMore,
    markLatestSeen,
    mode,
    normalizedLatestVersion,
    open,
    seenLatestVersions,
    visibleReleases,
  ]);

  useEffect(() => {
    if (!open || mode !== "all" || !hasMore) return;
    const viewport = getViewport(contentScrollRef.current);
    const sentinel = sentinelRef.current;
    if (!viewport || !sentinel || typeof IntersectionObserver === "undefined") return;

    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          loadMore();
        }
      },
      {
        root: viewport,
        rootMargin: `0px 0px ${LOAD_MORE_MARGIN_PX}px 0px`,
      },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [hasMore, loadMore, mode, open, visibleReleases.length]);

  const openExternal = useCallback(
    (url: string) => {
      void openUrl(url).catch(() => {
        onError(t("无法打开更新日志，请稍后重试。"));
      });
    },
    [onError, t],
  );

  const showUpdateFooter = mode === "release" || hasNewerVersion;
  const badgeColClass =
    language === "ja"
      ? "sm:w-[96px]"
      : language === "en"
        ? "sm:w-[72px]"
        : language === "ko"
          ? "sm:w-[56px]"
          : "sm:w-[44px]";

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        ref={dialogContentRef}
        showCloseButton={false}
        onOpenAutoFocus={(event) => {
          event.preventDefault();
          dialogContentRef.current?.focus();
        }}
        className={cn(
          "flex flex-col gap-0 overflow-hidden rounded-[14px] p-0 shadow-[0_12px_32px_rgba(0,0,0,0.55)]",
          mode === "all"
            ? "h-[min(84dvh,700px)] max-h-[84dvh] w-[calc(100%-2rem)] max-w-4xl"
            : "max-h-[84dvh] w-[calc(100%-2rem)] max-w-2xl",
        )}
      >
        <DialogHeader className="shrink-0 gap-1.5 border-b border-border px-6 py-4">
          <div className="flex items-center justify-between gap-3">
            <div className="flex min-w-0 flex-wrap items-center gap-2">
              <DialogTitle className="text-lg leading-7 font-bold">
                {mode === "release" ? t("更新详情") : t("更新日志")}
              </DialogTitle>
              <AppTooltip content={t("在 GitHub 查看")}>
                <button
                  type="button"
                  aria-label={t("在 GitHub 查看")}
                  className="inline-flex size-6 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                  onClick={() => openExternal(remoteUrl)}
                >
                  <ExternalLink className="size-4" aria-hidden="true" />
                </button>
              </AppTooltip>
              {syncing ? <Spinner className="size-3.5 text-muted-foreground" aria-hidden="true" /> : null}
            </div>
            <DialogClose
              aria-label={t("关闭")}
              className="inline-flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              <X className="size-4" aria-hidden="true" />
            </DialogClose>
          </div>
          {!syncing && offlineFallback ? (
            <p className="flex flex-wrap items-center gap-2 text-caption text-muted-foreground">
              <span>{t("暂未连接 GitHub，当前展示本地缓存内容")}</span>
              <button
                type="button"
                className="inline-flex cursor-pointer items-center gap-1 text-foreground underline underline-offset-4 hover:opacity-85"
                onClick={() => void syncRemote()}
              >
                <RefreshCw className="size-3" aria-hidden="true" />
                {t("重试同步")}
              </button>
            </p>
          ) : null}
        </DialogHeader>

        <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
          {mode === "all" && allReleases.length > 0 ? (
            <aside
              ref={sidebarScrollRef}
              className="hidden w-[172px] shrink-0 flex-col border-r border-border bg-popover sm:flex"
            >
              <ScrollArea
                type="hover"
                className="min-h-0 flex-1 [&>[data-slot=scroll-area-viewport]]:h-full [&>[data-slot=scroll-area-viewport]>div]:!block [&>[data-slot=scroll-area-viewport]>div]:w-full [&_[data-slot=scroll-area-thumb]]:bg-scrollbar-thumb-strong hover:[&_[data-slot=scroll-area-thumb]]:bg-scrollbar-thumb-strong-hover"
              >
                <nav className="flex flex-col gap-3 px-2.5 py-3" aria-label={t("选择版本")}>
                  {monthGroups.map((group) => (
                    <div key={group.key} className="flex flex-col gap-0.5">
                      <div className="flex h-7 items-center px-2 py-1 text-xs leading-4 font-normal text-muted-foreground">
                        <span className="min-w-0 truncate">{group.label}</span>
                      </div>
                      <div className="flex flex-col gap-0.5">
                        {group.releases.map((release) => {
                          const norm = normalizeVersion(release.version);
                          const isActive = activeVersion === release.version;
                          const isCurrent = norm === normalizedCurrentVersion;
                          const isUnreadLatest = Boolean(
                            hasNewerVersion &&
                              normalizedLatestVersion &&
                              norm === normalizedLatestVersion &&
                              !seenLatestVersions.has(norm),
                          );
                          return (
                            <button
                              key={release.version}
                              ref={(node) => {
                                if (node) {
                                  sidebarItemRefs.current[release.version] = node;
                                } else {
                                  delete sidebarItemRefs.current[release.version];
                                }
                              }}
                              type="button"
                              aria-current={isActive ? "true" : undefined}
                              className={cn(
                                "flex w-full items-center gap-1.5 rounded-md px-2.5 py-1.5 text-left text-caption leading-5 tabular-nums transition-colors",
                                isActive
                                  ? "bg-accent font-medium text-foreground"
                                  : "text-muted-foreground hover:bg-accent/45 hover:text-foreground",
                              )}
                              onClick={() => handleSelectVersion(release.version)}
                            >
                              <span className="truncate">{release.version}</span>
                              {isUnreadLatest ? (
                                <AppTooltip content={t("最新版本")}>
                                  <span
                                    className="size-1.5 shrink-0 rounded-full bg-status-success"
                                    aria-label={t("最新版本")}
                                  />
                                </AppTooltip>
                              ) : isCurrent ? (
                                <AppTooltip content={t("当前版本")}>
                                  <span
                                    className="size-1.5 shrink-0 rounded-full bg-muted-foreground"
                                    aria-label={t("当前版本")}
                                  />
                                </AppTooltip>
                              ) : null}
                            </button>
                          );
                        })}
                      </div>
                    </div>
                  ))}
                </nav>
              </ScrollArea>
            </aside>
          ) : null}

          <div className="flex min-h-0 min-w-0 flex-1 flex-col">
            {mode === "all" && allReleases.length > 0 ? (
              <div className="shrink-0 border-b border-border px-4 py-2.5 sm:hidden">
                <select
                  aria-label={t("选择版本")}
                  value={activeVersion ?? allReleases[0].version}
                  onChange={(event) => handleSelectVersion(event.target.value)}
                  className="h-8 w-full rounded-md border border-input bg-background px-2.5 text-caption text-foreground"
                >
                  {monthGroups.map((group) => (
                    <optgroup key={group.key} label={group.label}>
                      {group.releases.map((release) => {
                        const shortDate = formatShortDate(release.date);
                        return (
                          <option key={release.version} value={release.version}>
                            {shortDate ? `${release.version} (${shortDate})` : release.version}
                          </option>
                        );
                      })}
                    </optgroup>
                  ))}
                </select>
              </div>
            ) : null}

            <div ref={contentScrollRef} className="flex min-h-0 min-w-0 flex-1 flex-col">
              <ScrollArea
                type="always"
                className={cn(
                  "min-h-0 flex-1 [&>[data-slot=scroll-area-viewport]>div]:!block [&>[data-slot=scroll-area-viewport]>div]:w-full [&>[data-slot=scroll-area-viewport]>div]:min-w-0 [&_[data-slot=scroll-area-thumb]]:bg-scrollbar-thumb-strong hover:[&_[data-slot=scroll-area-thumb]]:bg-scrollbar-thumb-strong-hover",
                  mode === "all"
                    ? "[&>[data-slot=scroll-area-viewport]]:h-full"
                    : "[&>[data-slot=scroll-area-viewport]]:h-auto [&>[data-slot=scroll-area-viewport]]:max-h-[calc(84dvh-132px)]",
                )}
              >
                <div className="box-border flex w-full min-w-0 flex-col gap-7 px-5 py-5 sm:pl-6 sm:pr-[18px]">
                  {visibleReleases.length === 0 ? (
                    <p className="py-10 text-center text-muted-foreground">
                      {t("暂无可展示的更新日志。")}
                    </p>
                  ) : (
                    visibleReleases.map((release) => {
                      const norm = normalizeVersion(release.version);
                      const hasDetails = release.sections.some((section) =>
                        section.items.some((item) => item.children.length > 0),
                      );
                      const isExpanded = Boolean(expandedVersions[norm]);
                      const isLatestUpdate = Boolean(
                        hasNewerVersion &&
                          normalizedLatestVersion &&
                          norm === normalizedLatestVersion,
                      );
                      const isCurrent =
                        mode === "all" && !isLatestUpdate && norm === normalizedCurrentVersion;
                      const rows = flattenReleaseRows(release.sections);

                      return (
                        <section
                          key={release.version}
                          ref={(node) => {
                            if (node) {
                              sectionRefs.current[release.version] = node;
                            } else {
                              delete sectionRefs.current[release.version];
                            }
                          }}
                          className="flex min-w-0 scroll-mt-3 flex-col gap-3.5"
                        >
                          <div className="flex min-w-0 flex-col gap-2.5">
                            <div className="flex min-w-0 flex-wrap items-center justify-between gap-x-4 gap-y-1.5">
                              <div className="flex min-w-0 flex-wrap items-center gap-2.5">
                                <h3 className="min-w-0 truncate text-base leading-6 font-bold text-foreground tabular-nums">
                                  {release.version}
                                </h3>
                                {isLatestUpdate ? (
                                  <Badge
                                    variant="outline"
                                    className="border-status-success text-xs leading-4 font-medium text-status-success"
                                  >
                                    {t("最新版本")}
                                  </Badge>
                                ) : isCurrent ? (
                                  <Badge
                                    variant="outline"
                                    className="text-xs leading-4 font-medium text-muted-foreground"
                                  >
                                    {t("当前版本")}
                                  </Badge>
                                ) : null}
                              </div>
                              <div className="flex shrink-0 items-center gap-2">
                                {hasDetails ? (
                                  <button
                                    type="button"
                                    aria-expanded={isExpanded}
                                    className="inline-flex shrink-0 cursor-pointer items-center gap-1 text-caption leading-[21px] text-muted-foreground transition-colors hover:text-foreground"
                                    onClick={() => toggleReleaseDetails(release.version)}
                                  >
                                    <span>{isExpanded ? t("收起详情") : t("展开详情")}</span>
                                    {isExpanded ? (
                                      <ChevronUp className="size-3.5" aria-hidden="true" />
                                    ) : (
                                      <ChevronDown className="size-3.5" aria-hidden="true" />
                                    )}
                                  </button>
                                ) : null}
                                {release.date ? (
                                  <span className="shrink-0 text-caption leading-5 text-muted-foreground tabular-nums">
                                    {release.date}
                                  </span>
                                ) : null}
                              </div>
                            </div>
                            <div className="h-px w-full bg-border" />
                          </div>

                          {rows.length === 0 ? (
                            <p className="text-caption leading-[21px] text-muted-foreground">
                              {t("暂未获取到该版本的详细更新说明，可点击上方图标前往 GitHub 查看。")}
                            </p>
                          ) : (
                            <div className="flex min-w-0 flex-col">
                              {rows.map((row, rowIndex) => {
                                const style = categoryStyles[row.category];
                                const categoryLabel = t(style.labelKey);
                                const isFirstRow = rowIndex === 0;
                                const isLastRow = rowIndex === rows.length - 1;
                                const collapsedHeadline =
                                  row.item.children.length > 0 && !isExpanded
                                    ? row.item.text.replace(/[：:]\s*$/, "")
                                    : row.item.text;
                                return (
                                  <div
                                    key={rowIndex}
                                    className="flex min-w-0 items-stretch sm:gap-8"
                                  >
                                    <div className={cn("hidden shrink-0 justify-start pt-px sm:flex", badgeColClass)}>
                                      {row.isFirstInSection ? (
                                        <AppTooltip content={row.sectionTitle || categoryLabel}>
                                          <Badge
                                            variant={style.variant}
                                            className={cn(
                                              "h-[18px] border-0 px-2 py-0.5 text-[11px] leading-none",
                                              style.badgeClass,
                                            )}
                                          >
                                            {categoryLabel}
                                          </Badge>
                                        </AppTooltip>
                                      ) : null}
                                    </div>

                                    <div className="flex min-w-0 flex-1 items-stretch gap-3">
                                      <div className="relative flex w-3.5 shrink-0 justify-center">
                                        {!isFirstRow ? (
                                          <span
                                            className="absolute top-0 left-1/2 h-[11px] w-px -translate-x-1/2 bg-border"
                                            aria-hidden="true"
                                          />
                                        ) : null}
                                        {!isLastRow ? (
                                          <span
                                            className="absolute top-[11px] bottom-0 left-1/2 w-px -translate-x-1/2 bg-border"
                                            aria-hidden="true"
                                          />
                                        ) : null}
                                        <span
                                          className={cn(
                                            "relative z-10 mt-[8px] size-1.5 shrink-0 rounded-full",
                                            style.dotClass,
                                          )}
                                          aria-hidden="true"
                                        />
                                      </div>

                                      <div
                                        className={cn(
                                          "flex min-w-0 flex-1 flex-col gap-2",
                                          !isLastRow && "pb-3.5",
                                        )}
                                      >
                                        {row.isFirstInSection ? (
                                          <div className="sm:hidden">
                                            <AppTooltip content={row.sectionTitle || categoryLabel}>
                                              <Badge
                                                variant={style.variant}
                                                className={cn(
                                                  "h-[18px] border-0 px-2 py-0.5 text-[11px] leading-none",
                                                  style.badgeClass,
                                                )}
                                              >
                                                {categoryLabel}
                                              </Badge>
                                            </AppTooltip>
                                          </div>
                                        ) : null}
                                        <p className="min-w-0 break-words text-caption leading-[21px] text-muted-foreground [overflow-wrap:anywhere]">
                                          {renderInline(collapsedHeadline, openExternal)}
                                        </p>
                                        {isExpanded && row.item.children.length > 0 ? (
                                          <div className="flex min-w-0 flex-col">
                                            {row.item.children.map((child, childIndex) => {
                                              const isFirstChild = childIndex === 0;
                                              const isLastChild =
                                                childIndex === row.item.children.length - 1;
                                              return (
                                                <div
                                                  key={childIndex}
                                                  className="flex min-w-0 items-stretch gap-2 text-caption leading-[21px] text-muted-foreground/90"
                                                >
                                                  <div className="relative flex w-3 shrink-0 justify-center">
                                                    {!isFirstChild ? (
                                                      <span
                                                        className="absolute top-0 left-1/2 h-[11px] w-px -translate-x-1/2 bg-border"
                                                        aria-hidden="true"
                                                      />
                                                    ) : null}
                                                    {!isLastChild ? (
                                                      <span
                                                        className="absolute top-[11px] bottom-0 left-1/2 w-px -translate-x-1/2 bg-border"
                                                        aria-hidden="true"
                                                      />
                                                    ) : null}
                                                    <span
                                                      className="relative z-10 mt-[9px] size-1 shrink-0 rounded-full bg-muted-foreground/70"
                                                      aria-hidden="true"
                                                    />
                                                  </div>
                                                  <p
                                                    className={cn(
                                                      "min-w-0 flex-1 break-words [overflow-wrap:anywhere]",
                                                      !isLastChild && "pb-1.5",
                                                    )}
                                                  >
                                                    {renderInline(child, openExternal)}
                                                  </p>
                                                </div>
                                              );
                                            })}
                                          </div>
                                        ) : null}
                                      </div>
                                    </div>
                                  </div>
                                );
                              })}
                            </div>
                          )}
                        </section>
                      );
                    })
                  )}

                  {mode === "all" && allReleases.length > 0 ? (
                    hasMore ? (
                      <div
                        ref={sentinelRef}
                        className="flex items-center justify-center py-2 text-caption text-muted-foreground/80"
                      >
                        {t("向下滚动加载更多（{0} / {1}）", visibleReleases.length, allReleases.length)}
                      </div>
                    ) : allReleases.length > PAGE_SIZE ? (
                      <p className="py-1 text-center text-caption text-muted-foreground/65">
                        {t("已显示全部版本")}
                      </p>
                    ) : null
                  ) : null}
                </div>
              </ScrollArea>
            </div>
          </div>
        </div>

        {showUpdateFooter ? (
          <DialogFooter className="shrink-0 flex-row justify-end border-t border-border px-6 py-3.5">
            {canInstallInApp ? (
              <Button
                variant="default"
                size="sm"
                disabled={installing}
                onClick={() => {
                  onOpenChange(false);
                  onTriggerUpdate?.();
                }}
              >
                {installing ? t("更新中…") : t("立即更新")}
              </Button>
            ) : (
              <Button
                variant="default"
                size="sm"
                onClick={() => {
                  onOpenChange(false);
                  onOpenReleases?.();
                }}
              >
                {t("前往下载")}
              </Button>
            )}
          </DialogFooter>
        ) : null}
      </DialogContent>
    </Dialog>
  );
}
