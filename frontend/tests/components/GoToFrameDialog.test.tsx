/**
 * GoToFrameDialog Component Tests
 */

import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent } from "@/test/test-utils";
import { GoToFrameDialog } from "@/components/GoToFrameDialog";

const defaultProps = {
  isOpen: true,
  onClose: vi.fn(),
  currentIndex: 4, // shows "4": frame numbers are 0-based everywhere (#706)
  totalFrames: 100,
  onGoTo: vi.fn(),
};

describe("GoToFrameDialog", () => {
  it("renders when open", () => {
    render(<GoToFrameDialog {...defaultProps} />);
    expect(screen.getByText("Go to Frame")).toBeInTheDocument();
  });

  it("does not render when closed", () => {
    const { container } = render(
      <GoToFrameDialog {...defaultProps} isOpen={false} />,
    );
    expect(container.firstChild).toBeNull();
  });

  it("shows the current frame index in the input (0-based)", () => {
    render(<GoToFrameDialog {...defaultProps} currentIndex={0} />);
    const input = screen.getByRole("spinbutton") as HTMLInputElement;
    expect(input.value).toBe("0");
    expect(input).toHaveAttribute("min", "0");
    expect(input).toHaveAttribute("max", "99");
  });

  it("passes the typed number through to onGoTo unchanged", () => {
    const onGoTo = vi.fn();
    render(<GoToFrameDialog {...defaultProps} onGoTo={onGoTo} />);

    const input = screen.getByRole("spinbutton");
    fireEvent.change(input, { target: { value: "10" } });
    fireEvent.click(screen.getByText("Go"));

    expect(onGoTo).toHaveBeenCalledWith(10);
  });

  it("shows error for out-of-range frame number", () => {
    render(<GoToFrameDialog {...defaultProps} totalFrames={50} />);

    const input = screen.getByRole("spinbutton");
    fireEvent.change(input, { target: { value: "999" } });
    fireEvent.click(screen.getByText("Go"));

    expect(screen.getByRole("alert")).toBeInTheDocument();
    expect(screen.getByRole("alert").textContent).toBe(
      "Enter a number between 0 and 49",
    );
  });

  it("goes to frame 0 and to the last frame", () => {
    const onGoTo = vi.fn();
    render(<GoToFrameDialog {...defaultProps} onGoTo={onGoTo} />);
    const input = screen.getByRole("spinbutton");

    fireEvent.change(input, { target: { value: "0" } });
    fireEvent.click(screen.getByText("Go"));
    expect(onGoTo).toHaveBeenLastCalledWith(0);

    fireEvent.change(input, { target: { value: "99" } });
    fireEvent.click(screen.getByText("Go"));
    expect(onGoTo).toHaveBeenLastCalledWith(99);
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it.each(["100", "-1", "", "2.5"])(
    "shows an error and does not navigate for %j",
    (value) => {
      const onGoTo = vi.fn();
      render(<GoToFrameDialog {...defaultProps} onGoTo={onGoTo} />);

      const input = screen.getByRole("spinbutton");
      fireEvent.change(input, { target: { value } });
      fireEvent.click(screen.getByText("Go"));

      expect(screen.getByRole("alert")).toBeInTheDocument();
      expect(onGoTo).not.toHaveBeenCalled();
    },
  );

  it("calls onClose when Cancel is clicked", () => {
    const onClose = vi.fn();
    render(<GoToFrameDialog {...defaultProps} onClose={onClose} />);
    fireEvent.click(screen.getByText("Cancel"));
    expect(onClose).toHaveBeenCalled();
  });

  it("calls onClose when Escape key is pressed", () => {
    const onClose = vi.fn();
    render(<GoToFrameDialog {...defaultProps} onClose={onClose} />);
    fireEvent.keyDown(screen.getByRole("spinbutton"), { key: "Escape" });
    expect(onClose).toHaveBeenCalled();
  });

  it("submits on Enter key", () => {
    const onGoTo = vi.fn();
    render(<GoToFrameDialog {...defaultProps} onGoTo={onGoTo} />);

    const input = screen.getByRole("spinbutton");
    fireEvent.change(input, { target: { value: "3" } });
    fireEvent.keyDown(input, { key: "Enter" });

    expect(onGoTo).toHaveBeenCalledWith(3);
  });

  it("shows max frame number in label", () => {
    render(<GoToFrameDialog {...defaultProps} totalFrames={200} />);
    expect(screen.getByText(/0–199/)).toBeInTheDocument();
  });
});
