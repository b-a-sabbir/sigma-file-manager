<!-- SPDX-License-Identifier: GPL-3.0-or-later
License: GNU GPLv3 or later. See the license file in the project root for more information.
Copyright © 2021 - present Aleksey Hoffman. All rights reserved.
-->

<script setup lang="ts">
import {
  ref,
  computed,
  watch,
  nextTick,
  onMounted,
  onUnmounted,
  markRaw,
} from 'vue';
import { useI18n } from 'vue-i18n';
import { Button } from '@/components/ui/button';
import { ScrollArea } from '@/components/ui/scroll-area';
import {
  DropdownMenu,
  DropdownMenuTrigger,
  DropdownMenuContent,
  DropdownMenuItem,
} from '@/components/ui/dropdown-menu';
import {
  Tooltip,
  TooltipTrigger,
  TooltipContent,
} from '@/components/ui/tooltip';
import { ContextMenuShortcut } from '@/components/ui/context-menu';
import {
  TextCursorIcon,
  CopyIcon,
  ClipboardPasteIcon,
  EllipsisVerticalIcon,
  FolderIcon,
  FolderRootIcon,
  ChevronRightIcon,
  FileIcon,
} from '@lucide/vue';
import { toast, ToastStatic } from '@/components/ui/toaster';
import { DirEntryInteractive } from '@/components/dir-entry-interactive';
import { registerDropContainer, unregisterDropContainer } from '@/composables/use-drop-target-registry';
import { useShortcutsStore } from '@/stores/runtime/shortcuts';
import { usePlatformStore } from '@/stores/runtime/platform';
import normalizePath, { getPathDisplayName } from '@/utils/normalize-path';
import { expandLeadingTilde } from '@/utils/expand-leading-tilde';
import { invoke } from '@tauri-apps/api/core';
import { useUserPathsStore } from '@/stores/storage/user-paths';
import {
  buildLocationsDirectoryFromDrives,
  resolveDirectoryContents,
  resolveDirEntry,
} from '@/utils/virtual-locations';
import { useDrives } from '@/modules/home/composables/use-drives';
import { useOpenCopiedPath } from './composables/use-open-copied-path';
import { buildAddressBarParts } from './address-bar-parts';
import type { DirEntry } from '@/types/dir-entry';
import { addressBarTrimmedQueryLooksLikeFilesystemPath } from './address-bar-editor-utils';

const props = defineProps<{
  currentPath: string;
}>();

const emit = defineEmits<{
  navigate: [path: string];
  openFile: [path: string];
  edit: [];
}>();

const { t } = useI18n();
const shortcutsStore = useShortcutsStore();
const platformStore = usePlatformStore();
const { drives } = useDrives();
const locationsDirectoryPaths = computed(() => {
  return buildLocationsDirectoryFromDrives(drives.value).entries.map(entry => entry.path);
});
const { openCopiedPath } = useOpenCopiedPath({
  openDirectory: path => emit('navigate', path),
  openFile: path => emit('openFile', path),
});
const openCopiedPathShortcutLabel = computed(() => shortcutsStore.getShortcutLabel('openCopiedPath'));

const addressBarRef = ref<HTMLElement | null>(null);
const breadcrumbsContainerRef = ref<HTMLElement | null>(null);
const separatorDropdowns = ref<{ [key: number]: string[] }>({});
const openSeparatorIndex = ref<number | null>(null);

const addressParts = computed(() => buildAddressBarParts(
  props.currentPath,
  platformStore.currentPlatform,
  t('locations'),
));

watch(() => props.currentPath, () => {
  nextTick(() => {
    scrollBreadcrumbsToEnd();
  });
});

function scrollBreadcrumbsToEnd() {
  if (breadcrumbsContainerRef.value) {
    breadcrumbsContainerRef.value.scrollLeft = breadcrumbsContainerRef.value.scrollWidth;
  }
}

async function loadSeparatorDirectories(index: number) {
  const part = addressParts.value[index];
  if (!part) return;

  if (part.useLocationsDropdown) {
    return;
  }

  try {
    const result = await resolveDirectoryContents(part.path);
    const directories = result.entries
      .filter(entry => entry.is_dir)
      .map(entry => ({
        path: entry.path,
        name: entry.name,
      }))
      .sort((a, b) => a.name.localeCompare(b.name));
    separatorDropdowns.value[index] = directories.map(d => d.path);
  }
  catch {
    separatorDropdowns.value[index] = [];
  }
}

function handleSeparatorNavigate(path: string) {
  emit('navigate', path);
}

function handleBreadcrumbsWheel(event: WheelEvent) {
  if (breadcrumbsContainerRef.value) {
    event.preventDefault();
    breadcrumbsContainerRef.value.scrollLeft += event.deltaY;
  }
}

function navigateToPart(path: string) {
  emit('navigate', path);
}

function openEditor() {
  emit('edit');
}

const PATH_LOOKUP_TIMEOUT_MS = 750;
const MAX_SUGGESTIONS = 50;

const userPathsStore = useUserPathsStore();
const isEditing = ref(false);
const editText = ref('');
const editHasError = ref(false);
const editInputRef = ref<HTMLInputElement | null>(null);
const suggestions = ref<DirEntry[]>([]);
const selectedSuggestionIndex = ref(-1);
const suggestionsStyle = ref<Record<string, string>>({});
let currentDirEntries: DirEntry[] = [];
let suggestionRequestId = 0;

function sortEntries(entries: DirEntry[]): DirEntry[] {
  return [...entries].sort((first, second) => {
    if (first.is_dir !== second.is_dir) {
      return first.is_dir ? -1 : 1;
    }

    return first.name.localeCompare(second.name);
  });
}

function stripTrailingSeparators(value: string): string {
  return normalizePath(value).replace(/[\\/]+$/, '').toLowerCase();
}

function isSamePath(first: string, second: string): boolean {
  return stripTrailingSeparators(first) === stripTrailingSeparators(second);
}

async function updateSuggestions() {
  const requestId = ++suggestionRequestId;
  const text = editText.value.trim();
  let source: DirEntry[] = currentDirEntries;
  let matcher: (entry: DirEntry) => boolean = () => true;

  if (text !== '' && !isSamePath(text, props.currentPath)) {
    const normalizedText = normalizePath(text);
    const expandedText = expandLeadingTilde(normalizedText, userPathsStore.userPaths.homeDir);
    const looksLikePath = expandedText !== normalizedText
      || addressBarTrimmedQueryLooksLikeFilesystemPath(normalizedText);

    if (looksLikePath) {
      const separatorIndex = Math.max(
        expandedText.lastIndexOf('/'),
        expandedText.lastIndexOf('\\'),
      );
      const directoryPart = separatorIndex >= 0 ? expandedText.slice(0, separatorIndex + 1) : '';
      const prefix = expandedText.slice(separatorIndex + 1).toLowerCase();

      if (directoryPart === '') {
        suggestions.value = [];
        selectedSuggestionIndex.value = -1;
        return;
      }

      try {
        const contents = await resolveDirectoryContents(directoryPart);

        if (requestId !== suggestionRequestId) {
          return;
        }

        source = contents.entries;
      }
      catch {
        if (requestId === suggestionRequestId) {
          suggestions.value = [];
          selectedSuggestionIndex.value = -1;
        }

        return;
      }

      matcher = entry => entry.name.toLowerCase().startsWith(prefix);
    }
    else {
      const needle = text.toLowerCase();
      matcher = entry => entry.name.toLowerCase().includes(needle);
    }
  }

  suggestions.value = sortEntries(source.filter(matcher)).slice(0, MAX_SUGGESTIONS);
  selectedSuggestionIndex.value = -1;
}

watch(editText, () => {
  if (isEditing.value) {
    void updateSuggestions();
  }
});

async function startInlineEdit() {
  if (isEditing.value) {
    return;
  }

  editText.value = props.currentPath;
  editHasError.value = false;
  suggestions.value = [];
  selectedSuggestionIndex.value = -1;
  currentDirEntries = [];

  const rect = addressBarRef.value?.getBoundingClientRect();

  if (rect) {
    suggestionsStyle.value = {
      left: `${rect.left}px`,
      top: `${rect.bottom + 4}px`,
      width: `${rect.width}px`,
    };
  }

  isEditing.value = true;

  await nextTick();
  editInputRef.value?.focus();
  editInputRef.value?.select();

  try {
    const contents = await resolveDirectoryContents(props.currentPath);
    currentDirEntries = contents.entries;
  }
  catch {
    currentDirEntries = [];
  }

  if (isEditing.value) {
    await updateSuggestions();
  }
}

function stopInlineEdit() {
  if (!isEditing.value) {
    return;
  }

  suggestionRequestId += 1;
  isEditing.value = false;
  editHasError.value = false;
  suggestions.value = [];
  selectedSuggestionIndex.value = -1;

  nextTick(() => {
    scrollBreadcrumbsToEnd();
  });
}

function openSuggestion(entry: DirEntry) {
  stopInlineEdit();

  if (entry.is_dir) {
    emit('navigate', entry.path);
  }
  else {
    emit('openFile', entry.path);
  }
}

function moveSuggestionSelection(offset: number) {
  const total = suggestions.value.length;

  if (total === 0) {
    return;
  }

  const nextIndex = selectedSuggestionIndex.value + offset;
  selectedSuggestionIndex.value = Math.min(Math.max(nextIndex, 0), total - 1);

  nextTick(() => {
    document
      .querySelector('.address-bar__suggestion--selected')
      ?.scrollIntoView({ block: 'nearest' });
  });
}

function completeSuggestion() {
  const index = selectedSuggestionIndex.value >= 0 ? selectedSuggestionIndex.value : 0;
  const entry = suggestions.value[index];

  if (!entry) {
    return;
  }

  const separator = entry.path.includes('\\') ? '\\' : '/';
  editText.value = entry.is_dir ? `${entry.path}${separator}` : entry.path;
}

async function submitInlineEdit() {
  const typedText = editText.value.trim();

  if (typedText === '') {
    stopInlineEdit();
    return;
  }

  // Explorer-like behavior: an existing path is opened, anything else is run as a command
  const normalizedText = normalizePath(typedText);
  const expandedPath = expandLeadingTilde(normalizedText, userPathsStore.userPaths.homeDir);
  const looksLikePath = expandedPath !== normalizedText
    || addressBarTrimmedQueryLooksLikeFilesystemPath(normalizedText);

  if (looksLikePath) {
    try {
      const entry = await resolveDirEntry(expandedPath, PATH_LOOKUP_TIMEOUT_MS);

      if (entry) {
        stopInlineEdit();

        if (entry.is_dir) {
          emit('navigate', entry.path);
        }
        else {
          emit('openFile', entry.path);
        }

        return;
      }
    }
    catch (error) {
      console.error('Path lookup failed:', error);
    }
  }

  try {
    const launched = await invoke<boolean>('run_address_bar_command', {
      command: typedText,
      workingDirectory: props.currentPath,
    });

    if (launched) {
      stopInlineEdit();
      return;
    }
  }
  catch (error) {
    console.error('Address bar command failed:', error);
  }

  editHasError.value = true;
}

function handleEditKeydown(event: KeyboardEvent) {
  // Keep typed keys away from global app shortcuts
  event.stopPropagation();

  if (event.key === 'ArrowDown') {
    event.preventDefault();
    moveSuggestionSelection(1);
    return;
  }

  if (event.key === 'ArrowUp') {
    event.preventDefault();
    moveSuggestionSelection(-1);
    return;
  }

  if (event.key === 'Tab') {
    event.preventDefault();
    completeSuggestion();
    return;
  }

  if (event.key === 'Enter') {
    event.preventDefault();
    const selectedEntry = suggestions.value[selectedSuggestionIndex.value];

    if (selectedEntry) {
      openSuggestion(selectedEntry);
      return;
    }

    void submitInlineEdit();
    return;
  }

  if (event.key === 'Escape') {
    event.preventDefault();
    stopInlineEdit();
  }
}

async function copyPathToClipboard() {
  try {
    await navigator.clipboard.writeText(props.currentPath);
    toast.custom(markRaw(ToastStatic), {
      componentProps: {
        data: {
          title: t('dialogs.localShareManagerDialog.addressCopiedToClipboard'),
          description: props.currentPath,
        },
      },
      duration: 2000,
    });
  }
  catch (error) {
    console.error('Failed to copy path:', error);
  }
}

let dropContainerId: number | null = null;

onMounted(() => {
  nextTick(() => {
    scrollBreadcrumbsToEnd();
  });

  dropContainerId = registerDropContainer({
    componentRef: addressBarRef,
    entriesContainerRef: addressBarRef,
    disableBackgroundDrop: true,
  });
});

onUnmounted(() => {
  if (dropContainerId !== null) {
    unregisterDropContainer(dropContainerId);
  }
});
</script>

<template>
  <div
    ref="addressBarRef"
    class="address-bar"
  >
    <DropdownMenu>
      <Tooltip>
        <TooltipTrigger as-child>
          <DropdownMenuTrigger as-child>
            <Button
              variant="ghost"
              size="icon"
              class="address-bar__menu-button"
            >
              <EllipsisVerticalIcon :size="16" />
            </Button>
          </DropdownMenuTrigger>
        </TooltipTrigger>
        <DropdownMenuContent
          :side="'bottom'"
          :align="'start'"
          class="address-bar__menu"
        >
          <DropdownMenuItem
            class="address-bar__menu-item-with-shortcut"
            @select="copyPathToClipboard"
          >
            <CopyIcon :size="16" />
            <span>{{ t('settings.addressBar.copyPathToClipboard') }}</span>
            <ContextMenuShortcut>{{ shortcutsStore.getShortcutLabel('copyCurrentDirectoryPath') }}</ContextMenuShortcut>
          </DropdownMenuItem>
          <DropdownMenuItem
            class="address-bar__menu-item-with-shortcut"
            @select="openCopiedPath"
          >
            <ClipboardPasteIcon :size="16" />
            <span>{{ t('settings.addressBar.openCopiedPath') }}</span>
            <ContextMenuShortcut>{{ openCopiedPathShortcutLabel }}</ContextMenuShortcut>
          </DropdownMenuItem>
        </DropdownMenuContent>
        <TooltipContent>
          {{ t('settings.addressBar.addressBarActions') }}
        </TooltipContent>
      </Tooltip>
    </DropdownMenu>
    <div
      v-if="!isEditing"
      ref="breadcrumbsContainerRef"
      class="address-bar__breadcrumbs"
      data-e2e-root="address-bar-breadcrumbs"
      :data-e2e-current-path="props.currentPath ?? ''"
      @wheel="handleBreadcrumbsWheel"
      @click="startInlineEdit"
    >
      <div class="address-bar__breadcrumbs-inner">
        <template
          v-for="(part, index) in addressParts"
          :key="index"
        >
          <DirEntryInteractive
            :path="part.path"
            :is-file="false"
            :disable-drop-target="part.disableDropTarget"
            :is-current-directory-context="part.isLast"
          >
            <button
              class="address-bar__part"
              :class="{ 'address-bar__part--last': part.isLast }"
              :title="part.displayRootIcon ? t('locations') : part.path"
              :aria-label="part.displayRootIcon ? t('locations') : part.name"
              @click.stop="!part.isLast && navigateToPart(part.path)"
            >
              <FolderRootIcon
                v-if="part.displayRootIcon"
                :size="14"
                class="address-bar__part-icon"
              />
              <template v-else>
                {{ part.name }}
              </template>
            </button>
          </DirEntryInteractive>
          <DropdownMenu
            v-if="!part.isLast"
            @update:open="(open: boolean) => {
              if (open) {
                loadSeparatorDirectories(index);
                openSeparatorIndex = index;
              } else {
                openSeparatorIndex = null;
              }
            }"
          >
            <DropdownMenuTrigger as-child>
              <button
                class="address-bar__separator"
                :title="t('settings.addressBar.showSiblingDirectories')"
                @click.stop
              >
                <ChevronRightIcon
                  :size="12"
                  :class="{ 'address-bar__separator-icon--open': openSeparatorIndex === index }"
                />
              </button>
            </DropdownMenuTrigger>
            <DropdownMenuContent
              :side="'bottom'"
              :align="'start'"
              class="address-bar__separator-menu"
            >
              <ScrollArea
                as-child
                class="address-bar__separator-menu-scroll"
              >
                <DropdownMenuItem
                  v-for="dirPath in part.useLocationsDropdown ? locationsDirectoryPaths : separatorDropdowns[index]"
                  :key="dirPath"
                  @select="handleSeparatorNavigate(dirPath)"
                >
                  <FolderIcon
                    :size="14"
                    class="address-bar__separator-menu-icon"
                  />
                  <span class="address-bar__separator-menu-path">{{ getPathDisplayName(dirPath) || dirPath }}</span>
                </DropdownMenuItem>
              </ScrollArea>
            </DropdownMenuContent>
          </DropdownMenu>
        </template>
      </div>
    </div>
    <input
      v-else
      ref="editInputRef"
      v-model="editText"
      class="address-bar__input"
      :class="{ 'address-bar__input--error': editHasError }"
      type="text"
      spellcheck="false"
      autocomplete="off"
      @input="editHasError = false"
      @keydown="handleEditKeydown"
      @blur="stopInlineEdit"
    >
    <Tooltip>
      <TooltipTrigger as-child>
        <Button
          variant="ghost"
          size="icon"
          class="address-bar__edit-button"
          @click="openEditor"
        >
          <TextCursorIcon :size="14" />
        </Button>
      </TooltipTrigger>
      <TooltipContent>
        <div class="address-bar__tooltip-row">
          {{ t('settings.addressBar.editAddress') }}
          <ContextMenuShortcut>{{ shortcutsStore.getShortcutLabel('toggleAddressBar') }}</ContextMenuShortcut>
        </div>
      </TooltipContent>
    </Tooltip>

    <Teleport to="body">
      <div
        v-if="isEditing && suggestions.length > 0"
        class="address-bar__suggestions"
        :style="suggestionsStyle"
        @mousedown.prevent
      >
        <button
          v-for="(entry, index) in suggestions"
          :key="entry.path"
          type="button"
          class="address-bar__suggestion"
          :class="{ 'address-bar__suggestion--selected': index === selectedSuggestionIndex }"
          @click="openSuggestion(entry)"
        >
          <FolderIcon
            v-if="entry.is_dir"
            :size="14"
          />
          <FileIcon
            v-else
            :size="14"
          />
          <span class="address-bar__suggestion-name">{{ entry.name }}</span>
        </button>
      </div>
    </Teleport>
  </div>
</template>

<style scoped>
.address-bar {
  position: relative;
  display: flex;
  overflow: hidden;
  min-width: 0;
  height: 36px;
  flex: 1;
  align-items: center;
  padding: 0 2px;
  border: 1px solid hsl(var(--border) / 50%);
  border-radius: var(--radius-md);
  background-color: hsl(var(--background) / 50%);
  gap: 2px;
  transition: background-color 0.15s, border-color 0.15s;
}

.address-bar:hover {
  border-color: hsl(var(--border));
  background-color: hsl(var(--muted) / 50%);
}

.address-bar__menu-button,
.address-bar__edit-button {
  width: 28px;
  height: 28px;
  flex-shrink: 0;
}

.address-bar__tooltip-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
}

.address-bar__breadcrumbs {
  display: flex;
  min-width: 0;
  height: 100%;
  flex: 1;
  align-items: center;
  padding: 0 2px;
  cursor: text;
  overflow-x: auto;
  scrollbar-width: none;
}

.address-bar__suggestions {
  position: fixed;
  z-index: 100;
  max-height: 320px;
  padding: 4px;
  border: 1px solid hsl(var(--border));
  border-radius: var(--radius-md);
  background-color: hsl(var(--background));
  box-shadow: 0 8px 24px hsl(0deg 0% 0% / 25%);
  overflow-y: auto;
}

.address-bar__suggestion {
  display: flex;
  width: 100%;
  align-items: center;
  padding: 6px 10px;
  border: none;
  border-radius: var(--radius-sm);
  background: transparent;
  color: hsl(var(--foreground));
  cursor: pointer;
  font-size: 13px;
  gap: 8px;
  text-align: start;
}

.address-bar__suggestion:hover {
  background-color: hsl(var(--secondary));
}

.address-bar__suggestion--selected {
  background-color: hsl(var(--primary) / 12%);
  box-shadow: inset 0 0 0 1px hsl(var(--primary) / 40%);
}

.address-bar__suggestion-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.address-bar__input {
  min-width: 0;
  height: 100%;
  flex: 1;
  padding: 0 8px;
  border: none;
  background: transparent;
  color: hsl(var(--foreground));
  font-size: 13px;
  outline: none;
}

.address-bar:has(.address-bar__input) {
  border-color: hsl(var(--ring));
}

.address-bar:has(.address-bar__input--error) {
  border-color: hsl(var(--destructive, 0 70% 50%));
}

.address-bar__breadcrumbs::-webkit-scrollbar {
  display: none;
}

.address-bar__breadcrumbs-inner {
  display: flex;
  min-width: max-content;
  align-items: center;
  padding-inline-end: 8px;
}

.address-bar__part {
  display: inline-flex;
  min-height: 26px;
  align-items: center;
  justify-content: center;
  padding: 4px 6px;
  border: none;
  border-radius: var(--radius-sm);
  background: transparent;
  color: hsl(var(--muted-foreground) / 70%);
  cursor: pointer;
  font-size: 13px;
  line-height: 18px;
  transition: background-color 0.1s, color 0.1s;
  white-space: nowrap;
}

.address-bar__part:focus-visible {
  outline: 2px solid hsl(var(--ring) / 50%);
  outline-offset: var(--ring-outline-offset);
}

.address-bar__part:hover:not(:disabled) {
  background-color: hsl(var(--secondary));
  color: hsl(var(--foreground));
}

.address-bar__part--last {
  color: hsl(var(--muted-foreground));
}

.address-bar__part-icon {
  flex-shrink: 0;
}

.address-bar__separator {
  padding: 4px 6px;
  border: none;
  border-radius: var(--radius-sm);
  background: transparent;
  color: hsl(var(--muted-foreground) / 60%);
  cursor: pointer;
  font-size: 13px;
  transition: background-color 0.1s, color 0.1s;
}

.address-bar__separator:hover {
  background-color: hsl(var(--secondary));
  color: hsl(var(--foreground));
}

.address-bar__separator:focus-visible {
  outline: 2px solid hsl(var(--ring) / 50%);
  outline-offset: var(--ring-outline-offset);
}

.address-bar__separator-icon--open {
  transform: rotate(90deg);
}

.address-bar__separator svg {
  transition: transform 0.1s ease-in-out;
}
</style>

<style>
.address-bar__menu.sigma-ui-dropdown-menu-content {
  min-width: 200px;
}

.address-bar__menu .sigma-ui-dropdown-menu-item {
  gap: 8px;
}

.address-bar__menu-item-with-shortcut {
  display: flex;
  align-items: center;
}

.address-bar__separator-menu.sigma-ui-dropdown-menu-content {
  min-width: 180px;
  max-width: 300px;
  padding: 0;
}

.address-bar__separator-menu-scroll {
  max-height: 250px;
  padding: 4px 0;
}

.address-bar__separator-menu .sigma-ui-dropdown-menu-item {
  padding: 6px 12px;
  font-size: 12px;
  gap: 8px;
}

.address-bar__separator-menu-path {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.address-bar .dir-entry-interactive[data-drag-over] > .address-bar__part {
  background-color: var(--drop-target-background);
  outline: var(--drop-target-outline);
  outline-offset: var(--drop-target-outline-offset);
}
</style>
