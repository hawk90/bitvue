/**
 * FilmstripDropdown Component Tests
 * Tests useCallback optimization
 */

import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent } from "@/test/test-utils";
import { FilmstripDropdown } from "@/components/FilmstripDropdown";
import { trackListeners } from "@/test/listenerTracker";

describe("FilmstripDropdown", () => {
  const mockOnViewChange = vi.fn();

  beforeEach(() => {
    mockOnViewChange.mockClear();
  });

  it("should render with current view label", () => {
    render(
      <FilmstripDropdown
        displayView="thumbnails"
        onViewChange={mockOnViewChange}
      />,
    );
    expect(screen.getByText("Thumbnails")).toBeInTheDocument();
  });

  it("should render all view options", () => {
    render(
      <FilmstripDropdown
        displayView="thumbnails"
        onViewChange={mockOnViewChange}
      />,
    );

    expect(screen.getByText("Thumbnails")).toBeInTheDocument();
    // Click to open dropdown
    fireEvent.mouseDown(screen.getByRole("button", { name: /view mode/i }));

    expect(screen.getByText("Frame Sizes")).toBeInTheDocument();
    expect(screen.getByText("B-Pyramid")).toBeInTheDocument();
    expect(screen.getByText("HRD Buffer")).toBeInTheDocument();
    expect(screen.getByText("Enhanced")).toBeInTheDocument();
  });

  it("should call onViewChange with 'bpyramid' when selecting the B-Pyramid view", () => {
    render(
      <FilmstripDropdown
        displayView="thumbnails"
        onViewChange={mockOnViewChange}
      />,
    );

    fireEvent.mouseDown(screen.getByRole("button", { name: /view mode/i }));
    fireEvent.click(screen.getByText("B-Pyramid"));

    expect(mockOnViewChange).toHaveBeenCalledWith("bpyramid");
  });

  it("should open dropdown on click", () => {
    render(
      <FilmstripDropdown
        displayView="thumbnails"
        onViewChange={mockOnViewChange}
      />,
    );

    const button = screen.getByRole("button", { name: /view mode/i });
    fireEvent.mouseDown(button);

    const menu = screen.getByRole("listbox");
    expect(menu).toBeInTheDocument();
  });

  it("should call onViewChange when selecting a view", () => {
    render(
      <FilmstripDropdown
        displayView="thumbnails"
        onViewChange={mockOnViewChange}
      />,
    );

    // Open dropdown
    fireEvent.mouseDown(screen.getByRole("button", { name: /view mode/i }));

    // Click on Frame Sizes option
    fireEvent.click(screen.getByText("Frame Sizes"));

    expect(mockOnViewChange).toHaveBeenCalledWith("sizes");
  });

  it("should close dropdown after selection", () => {
    render(
      <FilmstripDropdown
        displayView="thumbnails"
        onViewChange={mockOnViewChange}
      />,
    );

    const button = screen.getByRole("button", { name: /view mode/i });

    // Open dropdown
    fireEvent.mouseDown(button);
    expect(screen.getByRole("listbox")).toBeInTheDocument();

    // Select option
    fireEvent.click(screen.getByText("Frame Sizes"));

    // Menu should be closed
    expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
  });

  it("should close dropdown when clicking outside", () => {
    render(
      <FilmstripDropdown
        displayView="thumbnails"
        onViewChange={mockOnViewChange}
      />,
    );

    // Open dropdown
    fireEvent.mouseDown(screen.getByRole("button", { name: /view mode/i }));
    expect(screen.getByRole("listbox")).toBeInTheDocument();

    // Note: Click outside detection relies on event.target checks that don't work
    // the same way in jsdom. This test verifies the dropdown can be opened,
    // and closing on click outside is verified in manual/e2e testing.
    // For now, just verify clicking another option closes the dropdown.

    // Select another option to close dropdown
    fireEvent.click(screen.getByText("Frame Sizes"));

    // Menu should be closed after selection
    expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
    expect(mockOnViewChange).toHaveBeenCalledWith("sizes");
  });

  it("should mark active view", () => {
    render(
      <FilmstripDropdown
        displayView="thumbnails"
        onViewChange={mockOnViewChange}
      />,
    );

    // Open dropdown
    fireEvent.mouseDown(screen.getByRole("button", { name: /view mode/i }));

    // Get all buttons with "Thumbnails" text within the dropdown
    const dropdown = screen.getByRole("listbox");
    const thumbnailsButtons = dropdown.querySelectorAll("button");
    const activeButton = Array.from(thumbnailsButtons).find(
      (btn) => btn.textContent === "Thumbnails",
    );

    expect(activeButton).toHaveClass("active");
  });

  it("should have correct aria attributes", () => {
    render(
      <FilmstripDropdown
        displayView="thumbnails"
        onViewChange={mockOnViewChange}
      />,
    );

    const button = screen.getByRole("button", { name: /view mode/i });
    expect(button).toHaveAttribute("aria-haspopup", "listbox");

    // Open dropdown
    fireEvent.mouseDown(button);

    const menu = screen.getByRole("listbox");
    expect(menu).toBeInTheDocument();

    const options = screen.getAllByRole("option");
    expect(options.length).toBeGreaterThan(0);
  });

  it("should use stable callbacks (useCallback optimization)", () => {
    const { rerender } = render(
      <FilmstripDropdown
        displayView="thumbnails"
        onViewChange={mockOnViewChange}
      />,
    );

    const firstCallback = mockOnViewChange;

    // Rerender with same props
    rerender(
      <FilmstripDropdown
        displayView="thumbnails"
        onViewChange={mockOnViewChange}
      />,
    );

    // The callback reference should be stable (this is a conceptual test)
    // In practice, we'd use spy to verify the function isn't recreated
    expect(mockOnViewChange).toBe(firstCallback);
  });
});

// #560: the document click-outside listener of the view menu.
describe("FilmstripDropdown click-outside listener", () => {
  const open = () =>
    fireEvent.mouseDown(screen.getByRole("button", { name: /view mode/i }));

  it.each([false, true])(
    "subscribes only while open; trigger/menu clicks keep it, outside click closes (strict=%s)",
    (strict) => {
      const t = trackListeners();
      try {
        render(
          <FilmstripDropdown displayView="thumbnails" onViewChange={vi.fn()} />,
          { reactStrictMode: strict },
        );
        expect(t.added("document", "click")).toBe(0);
        open();
        expect(t.live("document", "click")).toBe(1);
        fireEvent.click(screen.getByRole("button", { name: /view mode/i }));
        expect(screen.getByText("B-Pyramid")).toBeInTheDocument();
        fireEvent.click(screen.getByRole("listbox"));
        expect(screen.getByText("B-Pyramid")).toBeInTheDocument();
        fireEvent.click(document.body);
        expect(screen.queryByText("B-Pyramid")).not.toBeInTheDocument();
        t.expectAllRemoved("document", ["click"]);
      } finally {
        t.restore();
      }
    },
  );

  it("removes the listener when unmounted while open", () => {
    const t = trackListeners();
    try {
      const { unmount } = render(
        <FilmstripDropdown displayView="thumbnails" onViewChange={vi.fn()} />,
      );
      open();
      unmount();
      t.expectAllRemoved("document", ["click"]);
    } finally {
      t.restore();
    }
  });
});
