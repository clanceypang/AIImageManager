import { Users } from "lucide-react";
import { useState } from "react";
import CoverImage from "./CoverImage";

export default function CharacterAvatar({
  hash,
  name,
}: {
  hash?: string | null;
  name?: string | null;
}) {
  const [broken, setBroken] = useState<string>();
  return (
    <span
      aria-hidden="true"
      data-avatar={hash && hash !== broken ? "cover" : "empty"}
      className="inline-flex h-8 w-8 shrink-0 items-center justify-center overflow-hidden rounded-full bg-[var(--bg-hover)]"
    >
      {hash && hash !== broken ? (
        <CoverImage
          name={name}
          hash={hash}
          shape="square"
          alt=""
          loading="lazy"
          className="h-full w-full"
          onError={() => setBroken(hash)}
        />
      ) : (
        <Users size={16} className="text-[var(--text-muted)]" />
      )}
    </span>
  );
}
