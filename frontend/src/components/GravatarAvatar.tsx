import { useState, type ImgHTMLAttributes, type ReactNode } from 'react';
import { useGravatar } from '../hooks/useGravatar';

type Props = Omit<ImgHTMLAttributes<HTMLImageElement>, 'src'> & {
  email: string | null | undefined;
  size: number;
  /** Shown while the avatar loads and whenever Gravatar cannot be reached. */
  fallback: ReactNode;
};

/** A Gravatar loaded through the backend (KT-2448), or its fallback. */
export function GravatarAvatar({ email, size, fallback, alt = '', ...img }: Props) {
  const src = useGravatar(email, size);
  // An image that does not decode shows the fallback, not a broken icon.
  const [broken, setBroken] = useState<string | null>(null);
  return src && src !== broken
    ? <img src={src} alt={alt} {...img} onError={() => setBroken(src)} />
    : <>{fallback}</>;
}
