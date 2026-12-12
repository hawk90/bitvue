import "./WelcomeHeader.css";

/**
 * Welcome screen header -- logo, app name, tagline. Pure presentation.
 */
export function WelcomeHeader() {
  return (
    <div className="welcome-header">
      <div className="welcome-logo" aria-hidden="true">
        <svg viewBox="0 0 80 80" fill="none" xmlns="http://www.w3.org/2000/svg">
          <rect x="8" y="12" width="24" height="56" rx="4" fill="#007acc" />
          <rect
            x="28"
            y="20"
            width="24"
            height="48"
            rx="4"
            fill="#007acc"
            opacity="0.8"
          />
          <rect
            x="48"
            y="28"
            width="24"
            height="40"
            rx="4"
            fill="#007acc"
            opacity="0.6"
          />
        </svg>
      </div>
      <div className="welcome-header-text">
        <h1 className="welcome-title">Bitvue</h1>
        <p className="welcome-subtitle">Video Bitstream Analyzer</p>
      </div>
    </div>
  );
}
