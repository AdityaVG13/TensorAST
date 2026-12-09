import * as React from "react";
export class Counter extends React.Component<{ step: number }, { count: number }> {
    state = { count: 0 };
    render() { return <button onClick={() => this.setState({ count: this.state.count + this.props.step })}>{this.state.count}</button>; }
}
