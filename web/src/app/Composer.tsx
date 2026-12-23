import { useEffect, useRef } from "react";
import {
  ArrowUp,
  ChevronDown,
  FolderGit2,
  Mic,
  MicOff,
  SlidersHorizontal,
} from "lucide-react";
import { useDictation } from "./useDictation";

export function Composer(props: {
  prompt: string;
  setPrompt: (text: string) => void;
  projects: string[];
  project: string;
  setProject?: (name: string) => void;
  effort: string;
  setEffort: (effort: string) => void;
  placeholder: string;
  disabled: boolean;
  submit: () => void;
}) {
  const { prompt, setPrompt } = props;
  const input = useRef<HTMLTextAreaElement>(null);
  const dictation = useDictation(prompt, setPrompt);
  const ready = !props.disabled && !!prompt.trim();

  // Grow with the text up to the limit in the stylesheet.
  useEffect(() => {
    const box = input.current;
    if (!box) return;
    box.style.height = "auto";
    box.style.height = `${box.scrollHeight}px`;
  }, [prompt]);

  return (
    <form
      className="composer"
      onSubmit={(e) => {
        e.preventDefault();
        if (!ready) return;
        dictation.stop();
        props.submit();
      }}
    >
      <div className="repo">
        <FolderGit2 size={15} />
        {props.setProject ? (
          <>
            <select
              aria-label="Project"
              value={props.project}
              onChange={(e) => props.setProject?.(e.target.value)}
            >
              {props.projects.map((name) => (
                <option key={name}>{name}</option>
              ))}
            </select>
            <ChevronDown size={13} />
          </>
        ) : (
          props.project
        )}
      </div>
      <textarea
        ref={input}
        rows={2}
        aria-label="Message to Tether"
        placeholder={props.placeholder}
        value={prompt}
        maxLength={4000}
        onChange={(e) => setPrompt(e.target.value)}
        onKeyDown={(e) => {
          const phone = window.matchMedia("(pointer: coarse)").matches;
          if (
            e.key === "Enter" &&
            !e.shiftKey &&
            !e.nativeEvent.isComposing &&
            !phone
          ) {
            e.preventDefault();
            e.currentTarget.form?.requestSubmit();
          }
        }}
      />
      {prompt.length > 3500 && (
        <small className="count">{4000 - prompt.length} characters left</small>
      )}
      <div className="toolbar">
        <label>
          <SlidersHorizontal size={14} />
          <select
            aria-label="Thinking effort"
            value={props.effort}
            onChange={(e) => props.setEffort(e.target.value)}
          >
            <option value="low">Low effort</option>
            <option value="medium">Medium effort</option>
            <option value="high">High effort</option>
          </select>
        </label>
        <div>
          {dictation.supported && (
            <>
              <button
                type="button"
                aria-label={`Dictation language: ${dictation.language === "en-US" ? "English" : "Sinhala"}. Switch`}
                onClick={dictation.switchLanguage}
              >
                {dictation.language === "en-US" ? "EN" : "සිං"}
              </button>
              <button
                type="button"
                aria-label={
                  dictation.listening ? "Stop dictation" : "Dictate message"
                }
                aria-pressed={dictation.listening}
                onClick={dictation.toggle}
              >
                {dictation.listening ? <MicOff size={17} /> : <Mic size={17} />}
              </button>
            </>
          )}
          <button
            type="submit"
            className="send"
            aria-label="Send message"
            disabled={!ready}
          >
            <ArrowUp size={18} />
          </button>
        </div>
      </div>
    </form>
  );
}
