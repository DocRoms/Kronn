export interface TtsVoice {
  id: string;
  label: string;
  gender: 'M' | 'F';
  quality: string;
}

export interface TtsLangVoices {
  label: string;
  voices: TtsVoice[];
  default: string;
}

type VoiceCatalog = Record<'fr' | 'en' | 'es', TtsLangVoices> & Record<string, TtsLangVoices>;

export const TTS_VOICES: VoiceCatalog = {
  fr: {
    label: 'Français',
    default: 'fr_FR-upmc-medium',
    voices: [
      { id: 'fr_FR-upmc-medium',   label: 'UPMC',  gender: 'M', quality: 'medium' },
      { id: 'fr_FR-siwis-medium',  label: 'Siwis', gender: 'F', quality: 'medium' },
      { id: 'fr_FR-tom-medium',    label: 'Tom',   gender: 'M', quality: 'medium' },
    ],
  },
  en: {
    label: 'English',
    default: 'en_US-hfc_female-medium',
    voices: [
      { id: 'en_US-hfc_female-medium', label: 'HFC Female', gender: 'F', quality: 'medium' },
      { id: 'en_US-hfc_male-medium',   label: 'HFC Male',   gender: 'M', quality: 'medium' },
      { id: 'en_US-lessac-medium',      label: 'Lessac',     gender: 'F', quality: 'medium' },
    ],
  },
  es: {
    label: 'Español',
    default: 'es_ES-sharvard-medium',
    voices: [
      { id: 'es_ES-sharvard-medium', label: 'Sharvard', gender: 'M', quality: 'medium' },
      { id: 'es_ES-davefx-medium',   label: 'DaveFX',   gender: 'M', quality: 'medium' },
      { id: 'es_MX-ald-medium',      label: 'Ald (MX)', gender: 'F', quality: 'medium' },
    ],
  },
};

import { config as configApi } from './api';

/** Sync fast-path: read the selected voice for a language from localStorage,
 *  falling back to the bundled default. Used for the immediate render before
 *  the backend fetch lands. */
export function getTtsVoiceId(lang: string): string {
  try {
    const stored = localStorage.getItem(`kronn:ttsVoice:${lang}`);
    const langVoices = TTS_VOICES[lang];
    if (stored && langVoices?.voices.some(v => v.id === stored)) return stored;
  } catch { /* ignore */ }
  return TTS_VOICES[lang]?.default ?? TTS_VOICES.fr.default;
}

/** Hydrate localStorage from the backend-stored voice map at app boot, so
 *  subsequent sync reads survive a Tauri WebView2 localStorage wipe. Skipped
 *  (silent) if the backend is unreachable. */
export async function hydrateTtsVoicesFromBackend(): Promise<void> {
  try {
    const map = await configApi.getTtsVoices();
    for (const [lang, voiceId] of Object.entries(map ?? {})) {
      const langVoices = TTS_VOICES[lang];
      if (langVoices?.voices.some(v => v.id === voiceId)) {
        try { localStorage.setItem(`kronn:ttsVoice:${lang}`, voiceId); } catch { /* ignore */ }
      }
    }
  } catch { /* offline — nothing to hydrate */ }
}

/** Store the selected voice for a language. Writes both localStorage (fast
 *  re-render) and backend (durable across Tauri restarts). */
export function setTtsVoiceId(lang: string, voiceId: string) {
  try { localStorage.setItem(`kronn:ttsVoice:${lang}`, voiceId); } catch { /* ignore */ }
  configApi.saveTtsVoice(lang, voiceId).catch(e => {
    console.warn(`Failed to persist TTS voice for ${lang} to backend:`, e);
  });
}
