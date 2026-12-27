import { createContext } from 'react';
import type { ContextFile } from '../types/generated';

export interface MessageFileLinkContextValue {
  attachments?: ContextFile[] | undefined;
  onOpenProjectFile?: ((path: string, line: number | null) => boolean | undefined | Promise<boolean>) | undefined;
  /** The address of a project file at a line: a modified click opens it in a new tab. */
  projectFilePath?: ((path: string, line: number | null) => string) | undefined;
  onOpenAttachment?: (file: ContextFile) => void;
}

export const MessageFileLinkContext = createContext<MessageFileLinkContextValue>({});
