export const MAX_NAME = 200;

// HTML maxLength counts UTF-16 units and silently truncates pasted text.
// Keep the full draft and count code points like Rust's chars().
export function invalidQuickName(name: string): boolean {
  return !name.trim() || Array.from(name).length > MAX_NAME;
}
