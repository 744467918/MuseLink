import { useEffect, useMemo, useRef, useState } from "react";
import { Calendar, ChevronLeft, ChevronRight, Clock } from "lucide-react";
import { useLanguage } from "@/lib/i18n";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { cn } from "@/lib/utils";

const HOURS = Array.from({ length: 24 }, (_, i) => i);
const MINUTES = Array.from({ length: 60 }, (_, i) => i);
const WEEKDAY_KEYS = ["一", "二", "三", "四", "五", "六", "日"] as const;

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

function formatYmd(year: number, monthIndex: number, day: number): string {
  return `${year}-${pad2(monthIndex + 1)}-${pad2(day)}`;
}

function parseYmd(value: string): { year: number; month: number; day: number } | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value.trim());
  if (!m) return null;
  const year = Number(m[1]);
  const month = Number(m[2]) - 1;
  const day = Number(m[3]);
  const d = new Date(year, month, day);
  if (d.getFullYear() !== year || d.getMonth() !== month || d.getDate() !== day) {
    return null;
  }
  return { year, month, day };
}

function parseHm(value: string): { hour: number; minute: number } {
  const m = /^(\d{2}):(\d{2})$/.exec(value.trim());
  if (!m) return { hour: 0, minute: 0 };
  const hour = Math.min(23, Math.max(0, Number(m[1])));
  const minute = Math.min(59, Math.max(0, Number(m[2])));
  return { hour, minute };
}

function offsetYmd(daysOffset: number): string {
  const d = new Date();
  d.setHours(0, 0, 0, 0);
  d.setDate(d.getDate() + daysOffset);
  return formatYmd(d.getFullYear(), d.getMonth(), d.getDate());
}

export function TimePicker({
  id,
  value,
  onChange,
  className,
  ariaLabel,
  disabled = false,
}: {
  id?: string;
  value: string;
  onChange: (value: string) => void;
  className?: string;
  ariaLabel?: string;
  disabled?: boolean;
}) {
  const { t } = useLanguage();
  const [open, setOpen] = useState(false);
  const { hour, minute } = useMemo(() => parseHm(value), [value]);
  const hourListRef = useRef<HTMLDivElement>(null);
  const minuteListRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const frame = window.requestAnimationFrame(() => {
      const centerSelected = (container: HTMLDivElement | null, attr: string, target: number) => {
        if (!container) return;
        const item = container.querySelector<HTMLElement>(`[data-${attr}="${target}"]`);
        if (!item) return;
        container.scrollTop = Math.max(
          0,
          item.offsetTop - container.clientHeight / 2 + item.clientHeight / 2,
        );
      };
      centerSelected(hourListRef.current, "hour", hour);
      centerSelected(minuteListRef.current, "minute", minute);
    });
    return () => window.cancelAnimationFrame(frame);
  }, [open]);

  const selectHour = (nextHour: number) => {
    onChange(`${pad2(nextHour)}:${pad2(minute)}`);
  };

  const selectMinute = (nextMinute: number) => {
    onChange(`${pad2(hour)}:${pad2(nextMinute)}`);
  };

  return (
    <Popover open={open} onOpenChange={setOpen} modal>
      <PopoverTrigger asChild>
        <button
          id={id}
          type="button"
          disabled={disabled}
          aria-label={ariaLabel}
          className={cn(
            "flex h-9 w-full cursor-pointer items-center justify-between gap-2 rounded-md border border-input bg-card/80 px-3 text-sm text-foreground transition-[border-color,background-color] outline-none hover:border-ring/70 focus-visible:border-ring data-[state=open]:border-ring disabled:cursor-not-allowed disabled:opacity-50",
            className,
          )}
        >
          <span className="font-mono tabular-nums">
            {pad2(hour)}:{pad2(minute)}
          </span>
          <Clock className="size-3.5 shrink-0 text-muted-foreground" />
        </button>
      </PopoverTrigger>
      <PopoverContent
        align="start"
        sideOffset={6}
        className="w-[216px] overflow-hidden p-0"
      >
        <div className="grid grid-cols-2 border-b border-border/80 bg-muted/30 text-center text-[11px] font-medium text-muted-foreground">
          <div className="border-r border-border/70 py-1.5">{t("时")}</div>
          <div className="py-1.5">{t("分")}</div>
        </div>
        <div className="grid grid-cols-2">
          <div
            ref={hourListRef}
            className="flex h-56 flex-col gap-0.5 overflow-y-auto border-r border-border/70 p-1.5"
          >
            {HOURS.map((h) => {
              const selected = h === hour;
              return (
                <button
                  key={h}
                  type="button"
                  data-hour={h}
                  onClick={() => selectHour(h)}
                  className={cn(
                    "flex h-8 shrink-0 cursor-pointer items-center justify-center rounded-md font-mono text-xs tabular-nums transition-colors",
                    selected
                      ? "bg-primary font-semibold text-primary-foreground"
                      : "text-foreground/85 hover:bg-accent hover:text-foreground",
                  )}
                >
                  {pad2(h)}
                </button>
              );
            })}
          </div>
          <div
            ref={minuteListRef}
            className="flex h-56 flex-col gap-0.5 overflow-y-auto p-1.5"
          >
            {MINUTES.map((m) => {
              const selected = m === minute;
              return (
                <button
                  key={m}
                  type="button"
                  data-minute={m}
                  onClick={() => selectMinute(m)}
                  className={cn(
                    "flex h-8 shrink-0 cursor-pointer items-center justify-center rounded-md font-mono text-xs tabular-nums transition-colors",
                    selected
                      ? "bg-primary font-semibold text-primary-foreground"
                      : "text-foreground/85 hover:bg-accent hover:text-foreground",
                  )}
                >
                  {pad2(m)}
                </button>
              );
            })}
          </div>
        </div>
      </PopoverContent>
    </Popover>
  );
}

export function DatePicker({
  id,
  value,
  minDate,
  onChange,
  className,
  ariaLabel,
  disabled = false,
}: {
  id?: string;
  value: string;
  minDate?: string;
  onChange: (value: string) => void;
  className?: string;
  ariaLabel?: string;
  disabled?: boolean;
}) {
  const { t, language } = useLanguage();
  const [open, setOpen] = useState(false);

  const todayYmd = offsetYmd(0);
  const tomorrowYmd = offsetYmd(1);
  const parsed = useMemo(() => parseYmd(value), [value]);
  const minParsed = useMemo(() => (minDate ? parseYmd(minDate) : null), [minDate]);

  const [viewYear, setViewYear] = useState<number>(() => parsed?.year ?? new Date().getFullYear());
  const [viewMonth, setViewMonth] = useState<number>(() => parsed?.month ?? new Date().getMonth());

  useEffect(() => {
    if (!open) return;
    if (parsed) {
      setViewYear(parsed.year);
      setViewMonth(parsed.month);
    } else {
      const now = new Date();
      setViewYear(now.getFullYear());
      setViewMonth(now.getMonth());
    }
  }, [open, parsed]);

  const monthTitle = useMemo(() => {
    const locale =
      language === "zh-CN" ? "zh-CN" : language === "ja" ? "ja-JP" : language === "ko" ? "ko-KR" : "en-US";
    return new Intl.DateTimeFormat(locale, { year: "numeric", month: "long" }).format(
      new Date(viewYear, viewMonth, 1),
    );
  }, [language, viewYear, viewMonth]);

  const canGoPrevMonth = useMemo(() => {
    if (!minParsed) return true;
    return viewYear > minParsed.year || (viewYear === minParsed.year && viewMonth > minParsed.month);
  }, [minParsed, viewYear, viewMonth]);

  const goMonth = (delta: number) => {
    const d = new Date(viewYear, viewMonth + delta, 1);
    setViewYear(d.getFullYear());
    setViewMonth(d.getMonth());
  };

  const cells = useMemo(() => {
    const firstDay = new Date(viewYear, viewMonth, 1);
    const startOffset = (firstDay.getDay() + 6) % 7; // Monday = 0
    const daysInMonth = new Date(viewYear, viewMonth + 1, 0).getDate();
    const totalCells = Math.ceil((startOffset + daysInMonth) / 7) * 7;
    const list: Array<{ ymd: string; day: number; inMonth: boolean; isDisabled: boolean }> = [];
    for (let i = 0; i < totalCells; i += 1) {
      const d = new Date(viewYear, viewMonth, 1 - startOffset + i);
      const ymd = formatYmd(d.getFullYear(), d.getMonth(), d.getDate());
      const inMonth = d.getFullYear() === viewYear && d.getMonth() === viewMonth;
      const isDisabled = Boolean(minDate && ymd < minDate);
      list.push({ ymd, day: d.getDate(), inMonth, isDisabled });
    }
    return list;
  }, [viewYear, viewMonth, minDate]);

  const handleSelect = (ymd: string) => {
    onChange(ymd);
    setOpen(false);
  };

  return (
    <Popover open={open} onOpenChange={setOpen} modal>
      <PopoverTrigger asChild>
        <button
          id={id}
          type="button"
          disabled={disabled}
          aria-label={ariaLabel}
          className={cn(
            "flex h-9 w-full cursor-pointer items-center justify-between gap-2 rounded-md border border-input bg-card/80 px-3 text-xs text-foreground transition-[border-color,background-color] outline-none hover:border-ring/70 focus-visible:border-ring data-[state=open]:border-ring disabled:cursor-not-allowed disabled:opacity-50",
            className,
          )}
        >
          <span className="truncate font-mono tabular-nums">
            {value || t("选择日期")}
          </span>
          <Calendar className="size-3.5 shrink-0 text-muted-foreground" />
        </button>
      </PopoverTrigger>
      <PopoverContent align="end" sideOffset={6} className="w-[272px] p-3">
        <div className="mb-2.5 flex items-center justify-between gap-2">
          <button
            type="button"
            disabled={!canGoPrevMonth}
            aria-label={t("上个月")}
            onClick={() => goMonth(-1)}
            className="inline-flex size-7 cursor-pointer items-center justify-center rounded-md border border-transparent text-muted-foreground transition-colors hover:border-border hover:bg-accent hover:text-foreground disabled:cursor-not-allowed disabled:opacity-35"
          >
            <ChevronLeft className="size-4" />
          </button>
          <span className="text-xs font-medium text-foreground">{monthTitle}</span>
          <button
            type="button"
            aria-label={t("下个月")}
            onClick={() => goMonth(1)}
            className="inline-flex size-7 cursor-pointer items-center justify-center rounded-md border border-transparent text-muted-foreground transition-colors hover:border-border hover:bg-accent hover:text-foreground"
          >
            <ChevronRight className="size-4" />
          </button>
        </div>

        <div className="mb-1 grid grid-cols-7 text-center text-[11px] font-medium text-muted-foreground">
          {WEEKDAY_KEYS.map((key) => (
            <span key={key} className="py-1">
              {t(key)}
            </span>
          ))}
        </div>

        <div className="grid grid-cols-7 gap-0.5">
          {cells.map((cell) => {
            const selected = cell.ymd === value;
            const isToday = cell.ymd === todayYmd;
            return (
              <button
                key={cell.ymd}
                type="button"
                disabled={cell.isDisabled}
                onClick={() => handleSelect(cell.ymd)}
                className={cn(
                  "flex h-8 w-full cursor-pointer items-center justify-center rounded-md font-mono text-xs tabular-nums transition-colors",
                  selected
                    ? "bg-primary font-semibold text-primary-foreground"
                    : cell.isDisabled
                      ? "cursor-not-allowed text-muted-foreground/30"
                      : cell.inMonth
                        ? "text-foreground hover:bg-accent"
                        : "text-muted-foreground/50 hover:bg-accent/60 hover:text-foreground/80",
                  !selected && isToday && "border border-ring/60",
                )}
              >
                {cell.day}
              </button>
            );
          })}
        </div>

        <div className="mt-2.5 flex items-center justify-end gap-1.5 border-t border-border/70 pt-2">
          <button
            type="button"
            disabled={Boolean(minDate && todayYmd < minDate)}
            onClick={() => handleSelect(todayYmd)}
            className={cn(
              "h-7 cursor-pointer rounded-md px-2 text-xs transition-colors",
              value === todayYmd
                ? "bg-accent font-medium text-foreground"
                : "text-muted-foreground hover:bg-accent/60 hover:text-foreground",
            )}
          >
            {t("今天")}
          </button>
          <button
            type="button"
            disabled={Boolean(minDate && tomorrowYmd < minDate)}
            onClick={() => handleSelect(tomorrowYmd)}
            className={cn(
              "h-7 cursor-pointer rounded-md px-2 text-xs transition-colors",
              value === tomorrowYmd
                ? "bg-accent font-medium text-foreground"
                : "text-muted-foreground hover:bg-accent/60 hover:text-foreground",
            )}
          >
            {t("明天")}
          </button>
        </div>
      </PopoverContent>
    </Popover>
  );
}
