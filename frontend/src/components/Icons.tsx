interface IconProps {
  size?: number;
  className?: string;
}

// A button or navigation link supplies the accessible name for its glyph.
function icon(path: string) {
  return function Icon({ size = 20, className }: IconProps) {
    return (
      <svg aria-hidden="true" focusable="false" className={className} width={size} height={size}
        viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.6"
        strokeLinecap="round" strokeLinejoin="round">
        <path d={path} />
      </svg>
    );
  };
}

export const BrowseIcon = icon("M2.5 4.5h15v11h-15z M3 12l4-4 4.5 4.5 2.5-2.5 3 3 M12.5 7h.1");
export const NewsgroupsIcon = icon("M2 3h13v9H7l-4 3v-3H2z M7 15h6l4 3v-3h1V7");
export const SavedViewsIcon = icon("M6 2.5h10v14l-5-3-5 3z M3 5v12");
export const TransfersIcon = icon("M5.5 15V3m-3 3 3-3 3 3 M14.5 5v12m-3-3 3 3 3-3");
export const RulesIcon = icon("M3 5h4m4 0h6 M3 10h8m4 0h2 M3 15h2m4 0h8 M7 3.5h4v3H7z M11 8.5h4v3h-4z M5 13.5h4v3H5z");
export const SettingsIcon = icon("m8 2-.5 2-2 1-2-.5-1.5 3 1.5 1.3v2.4L2 12.5l1.5 3 2-.5 2 1 .5 2h4l.5-2 2-1 2 .5 1.5-3-1.5-1.3V8.8L18 7.5l-1.5-3-2 .5-2-1-.5-2z M13 10a3 3 0 1 1-6 0 3 3 0 0 1 6 0z");
export const SearchIcon = icon("M13.5 8a5.5 5.5 0 1 1-11 0 5.5 5.5 0 0 1 11 0z M12 12l5 5");
export const CommandIcon = icon("M7 7H4.5A2.5 2.5 0 1 1 7 4.5V15.5A2.5 2.5 0 1 1 4.5 13h11a2.5 2.5 0 1 1-2.5 2.5v-11A2.5 2.5 0 1 1 15.5 7z");
export const FilterIcon = icon("M2 3.5h16l-6 7v5l-4 2v-7z");
export const SortIcon = icon("M5 3v14l-3-3m3 3 3-3 M10 5h7m-7 5h5m-5 5h3");
export const GridIcon = icon("M3 3h5.5v5.5H3z M11.5 3H17v5.5h-5.5z M3 11.5h5.5V17H3z M11.5 11.5H17V17h-5.5z");
export const ListIcon = icon("M3 5h1m3 0h10 M3 10h1m3 0h10 M3 15h1m3 0h10");
export const ThreadedIcon = icon("M4 3v11q0 2 2 2h3 M4 8h5 M10 6h7v4h-7z M10 14h7v4h-7z");
export const GalleryIcon = icon("M2 4h10v12H2z M15 4h3v5h-3z M15 12h3v4h-3z");
export const PanelLeftIcon = icon("M2.5 3.5h15v13h-15z M7.5 4v12");
export const PanelRightIcon = icon("M2.5 3.5h15v13h-15z M12.5 4v12");
export const PaletteIcon = icon("M10 2a8 8 0 1 0 0 16c2 0 3-1.5 2-3s-1-3 1.5-3H15c2 0 3-1 3-3 0-4-4-7-8-7z M6 8h.1 M9 5.5h.1 M13 6.5h.1 M5.5 11.5h.1");
export const KeyboardIcon = icon("M2 4.5h16v11H2z M5 8h.2m2.6 0H8m2.6 0h.2m2.6 0h.2 M5 11.5h.2m2.6 0H14");
export const RefreshIcon = icon("M17 7a7 7 0 0 0-12-2L2.5 8m0-4v4h4 M3 13a7 7 0 0 0 12 2l2.5-3m0 4v-4h-4");
export const DownloadIcon = icon("M10 2v10m-4-4 4 4 4-4 M3 13v4h14v-4");
export const PreviewIcon = icon("M1.5 10s3-6 8.5-6 8.5 6 8.5 6-3 6-8.5 6-8.5-6-8.5-6z M12.5 10a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0z");
export const BookmarkIcon = icon("M5 2.5h10v15l-5-3.5-5 3.5z");
export const ShieldIcon = icon("m10 2 7 2.5v5c0 4-3 6.5-7 8.5-4-2-7-4.5-7-8.5v-5z M7 10l2 2 4-4");
export const EyeOffIcon = icon("M2 2l16 16 M4.5 6C2.5 7.5 1.5 10 1.5 10S5 16 10 16q2 0 4-1 M8 4.3q1-.3 2-.3c5 0 8.5 6 8.5 6s-.7 1.4-2 2.8 M8 8a3 3 0 0 0 4 4");
export const BanIcon = icon("M17.5 10a7.5 7.5 0 1 1-15 0 7.5 7.5 0 0 1 15 0z M5 5l10 10");
export const TrashIcon = icon("M3 5h14 M7 5V2.5h6V5 M5 5l1 12h8l1-12 M8 8v6m4-6v6");
export const CheckIcon = icon("m3 10 4.5 4.5L17 5");
export const CloseIcon = icon("M4 4l12 12 M16 4 4 16");
export const ChevronLeftIcon = icon("m12.5 4-6 6 6 6");
export const ChevronRightIcon = icon("m7.5 4 6 6-6 6");
export const PlayIcon = icon("m5.5 3 11 7-11 7z");
export const StopIcon = icon("M4.5 4.5h11v11h-11z");
export const PauseIcon = icon("M5 3.5h3v13H5z M12 3.5h3v13h-3z");
export const SubtitlesIcon = icon("M2 4h16v12H2z M5 12.5h5 M12.5 12.5H15 M5 9.5h2 M9.5 9.5H15");
export const QualityIcon = icon("M3 6h7 M14 6h3 M3 14h3 M10 14h7 M14 6a2 2 0 1 1-4 0 2 2 0 0 1 4 0z M10 14a2 2 0 1 1-4 0 2 2 0 0 1 4 0z");
export const PlusIcon = icon("M10 3v14 M3 10h14");
export const LockIcon = icon("M4 8h12v9H4z M6.5 8V6a3.5 3.5 0 0 1 7 0v2 M10 11v3");
export const UnlockIcon = icon("M4 8h12v9H4z M6.5 8V6a3.5 3.5 0 0 1 6.8-1 M10 11v3");
export const FolderIcon = icon("M2 4h6l2 2h8v10H2z");
export const ArchiveIcon = icon("M2.5 3h15v4h-15z M4 7v10h12V7 M8 10h4");
/** A file that says what to download. */
export const NzbIcon = icon("M4.5 2H11l4.5 4.5V18h-11z M11 2v5h4.5 M10 9.5v5 M7.7 12.3l2.3 2.3 2.3-2.3");
export const ImageIcon = icon("M2.5 2.5h15v15h-15z M3 14l5-6 4 5 2-2 3 4 M13 6h.2");
export const VideoIcon = icon("M2 5h10v10H2z M12 8l5.5-3v10L12 12z");
export const FileIcon = icon("M4.5 2H11l4.5 4.5V18h-11z M11 2v5h4");
export const FileTextIcon = icon("M4.5 2H11l4.5 4.5V18h-11z M11 2v5h4.5 M7 10.5h6 M7 13.5h6");
export const AlertIcon = icon("m10 2 8 15H2z M10 7v4m0 2.5v.2");
export const InfoIcon = icon("M17.5 10a7.5 7.5 0 1 1-15 0 7.5 7.5 0 0 1 15 0z M10 9v5m0-8v.2");
export const CoffeeIcon = icon("M3 8h11v5a4 4 0 0 1-4 4H7a4 4 0 0 1-4-4z M14 9.5h1a2.5 2.5 0 0 1 0 5h-1.3 M6.5 2.5v2.5 M10.5 2.5v2.5");
export const CodeIcon = icon("m6.5 5.5-5 4.5 5 4.5 M13.5 5.5l5 4.5-5 4.5 M11.5 3l-3 14");
export const HistoryIcon = icon("M3.2 7.5a7.3 7.3 0 1 1-.5 3.5 M2.5 3.5v4.3h4.3 M10 6v4.3l3 1.7");
export const ReportIcon = icon("M2.5 3.5h15v10.5h-8l-4 3.5v-3.5h-3z M10 6v3.2m0 2.3v.1");
export const LogOutIcon = icon("M8 3H3v14h5 M7 10h10m-4-4 4 4-4 4");
export const HomeIcon = icon("M2.5 9.5 10 3l7.5 6.5 M4.5 8v9h4v-5h3v5h4V8");
export const CompassIcon = icon("M17.5 10a7.5 7.5 0 1 1-15 0 7.5 7.5 0 0 1 15 0z m-4.5-3-1.8 4.2L7 13l1.8-4.2z");
export const GroupsIcon = icon("M13 9.5a3 3 0 1 0-6 0 3 3 0 0 0 6 0z M4.5 17c.7-2.6 2.9-4 5.5-4s4.8 1.4 5.5 4 M5 8.5a2 2 0 1 1 0-4 M15 8.5a2 2 0 1 0 0-4 M1.5 13.5c.4-1.3 1.4-2.1 2.6-2.4 M18.5 13.5c-.4-1.3-1.4-2.1-2.6-2.4");
export const QueueIcon = icon("M3 5h.1 M6.5 5H17 M3 10h.1 M6.5 10H17 M3 15h.1 M6.5 15H17");
export const JobsIcon = icon("M2.5 4h15v4h-15z M9 4v4 M2.5 12h15v4h-15z M13 12v4");
export const BellIcon = icon("M5 14V9a5 5 0 0 1 10 0v5l1.5 1.5h-13z M8 17.5a2 2 0 0 0 4 0");
export const UserIcon = icon("M13.5 6.5a3.5 3.5 0 1 1-7 0 3.5 3.5 0 0 1 7 0z M3.5 18c.8-3.3 3.4-5 6.5-5s5.7 1.7 6.5 5");
export const ChevronDownIcon = icon("m5 7.5 5 5 5-5");
export const ChevronUpIcon = icon("m5 12.5 5-5 5 5");
export const ArrowUpIcon = icon("M10 16.5v-13 M4.5 9 10 3.5 15.5 9");
export const ArrowDownIcon = icon("M10 3.5v13 M4.5 11 10 16.5l5.5-5.5");
export const LayersIcon = icon("m10 2.5 7.5 4-7.5 4-7.5-4z M2.5 10l7.5 4 7.5-4 M2.5 13.5l7.5 4 7.5-4");
export const CountsIcon = icon("M3 3v14 M3 5.5h12 M3 10h7.5 M3 14.5h4");
export const TagIcon = icon("M2.5 3.5v6l8 8 7-7-8-8h-6z M6.5 6.5h.1");
export const CalendarIcon = icon("M3 4.5h14v12.5H3z M3 8.5h14 M6.5 2.5v4 M13.5 2.5v4");
export const PointerIcon = icon("M4 3l12.5 5.2-5.3 1.9-2 5.4z M11.3 10.2l4.7 4.8");
export const ClockIcon = icon("M17.5 10a7.5 7.5 0 1 1-15 0 7.5 7.5 0 0 1 15 0z M10 5.5V10l3 2");
export const DatabaseIcon = icon("M16 5c0 1.4-2.7 2.5-6 2.5S4 6.4 4 5s2.7-2.5 6-2.5S16 3.6 16 5z M4 5v10c0 1.4 2.7 2.5 6 2.5s6-1.1 6-2.5V5 M4 10c0 1.4 2.7 2.5 6 2.5s6-1.1 6-2.5");
export const CheckCircleIcon = icon("M17.5 10a7.5 7.5 0 1 1-15 0 7.5 7.5 0 0 1 15 0z M6.5 10l2.5 2.5 4.5-5");
export const SlidersIcon = icon("M3 5h8m4 0h2 M3 10h2m4 0h8 M3 15h10m4 0h0 M11 3v4 M5 8v4 M13 13v4");
export const GaugeIcon = icon("M3 14a7 7 0 1 1 14 0 M10 14l3.5-4.5 M2.5 14h2 M15.5 14h2");
export const MoreIcon = icon("M3.8 10a.7.7 0 1 0 1.4 0a.7.7 0 1 0-1.4 0 M9.3 10a.7.7 0 1 0 1.4 0a.7.7 0 1 0-1.4 0 M14.8 10a.7.7 0 1 0 1.4 0a.7.7 0 1 0-1.4 0");
export const ExternalIcon = icon("M11 3h6v6 M17 3l-8 8 M14 12v5H3V6h5");
export const UploadIcon = icon("M10 13V3m-4 4 4-4 4 4 M3 13v4h14v-4");
export const ZapIcon = icon("M11 2 4 11h5l-1 7 7-9h-5z");
export const MaximizeIcon = icon("M3 7.5V3h4.5 M12.5 3H17v4.5 M17 12.5V17h-4.5 M7.5 17H3v-4.5");
export const MinimizeIcon = icon("M7.5 3v4.5H3 M17 7.5h-4.5V3 M12.5 17v-4.5H17 M3 12.5h4.5V17");
export const DockIcon = icon("M2.5 3.5h15v13h-15z M10.5 10h5v4.5h-5z");
export const SlideshowIcon = icon("M2.5 4h15v10h-15z M8.5 6.7v4.6l3.8-2.3z M7 17h6");
export const GripIcon = icon("M7 5h.1 M7 10h.1 M7 15h.1 M13 5h.1 M13 10h.1 M13 15h.1");
export const UndoIcon = icon("M7 4 3 8l4 4 M3 8h9a4.5 4.5 0 0 1 0 9H8");
export const RedoIcon = icon("m13 4 4 4-4 4 M17 8H8a4.5 4.5 0 0 0 0 9h4");
